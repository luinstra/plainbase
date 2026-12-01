import { CancelledError, notifyManager, QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { act, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { beginAuthTransition, endAuthTransition, clearCsrfToken, csrfToken, withCsrf, MutationSessionChangedError } from "../api/csrf";
import { putPageRaw } from "../api/client";
import { readSessionForClient, useAdminReadLifetime } from "../api/adminReadLifetime";
import { AuthControls } from "../components/AuthControls";
import { sessionQuery, treeQuery } from "../api/queries";
import type { SessionResponse } from "../api/types";
import { createAppRouter } from "../router";
import { observeTransportSession } from "../api/sessionObservation";

const a: SessionResponse = { authenticated: true, username: "A", csrf_token: "A-token", auth_mode: "builtin" };
const b: SessionResponse = { ...a, username: "B", csrf_token: "B-token" };
const out: SessionResponse = { ...a, authenticated: false, username: null, csrf_token: null };
const tree = { roots: [] };
const names = ["tokens", "roles", "audit", "users"] as const;
const rows = (owner: string) => ({
  tokens: { tokens: [{ id: `${owner}-token-id`, label: `${owner}-only-token`, mode: "read-only" }] },
  roles: { roles: [{ issuer: "builtin", external_id: `${owner}-only-role`, role: "admin" }] },
  audit: { entries: [{ id: `${owner}-audit-id`, ts: "2026", principal_kind: "human", action: "MANAGE", resource: `${owner}-only-audit`, decision: "allowed" }] },
  users: { users: [{ id: `${owner}-user-id`, username: `${owner}-only-user` }] },
});
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>((done) => { resolve = done; }); return { promise, resolve }; }
function mount(client: QueryClient, path = "/admin") {
  const router = createAppRouter(client, createMemoryHistory({ initialEntries: [path] }));
  return { ...render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>), router, client };
}
function fixture(initial = a) {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  let current = initial;
  let read: (name: typeof names[number], signal: AbortSignal) => Promise<Response> = async (name) => Response.json(rows(current.username ?? "anonymous")[name]);
  let login = async () => { current = b; return Response.json({}); };
  let logout = async () => { current = out; return new Response(null, { status: 204 }); };
  let session = async () => Response.json(current);
  const reads: { name: string; signal: AbortSignal }[] = [];
  const mutations: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return session();
    if (url.endsWith("/login")) return login();
    if (url.endsWith("/logout")) return logout();
    const name = names.find((name) => url.includes(`/admin/${name}`));
    if (name && init?.method === "POST") { mutations.push(url); return new Response(null, { status: 204 }); }
    if (name) { const signal = init?.signal as AbortSignal; reads.push({ name, signal }); return read(name, signal); }
    return Response.json(tree);
  }));
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, retryOnMount: false, refetchOnWindowFocus: false } } });
  client.setQueryData(sessionQuery.queryKey, initial);
  client.setQueryData(treeQuery.queryKey, tree);
  return { client, reads, mutations, setRead: (fn: typeof read) => { read = fn; }, setLogin: (fn: typeof login) => { login = fn; },
    setLogout: (fn: typeof logout) => { logout = fn; }, setSession: (fn: typeof session) => { session = fn; },
    setCurrent: (value: SessionResponse) => { current = value; } };
}
type View = ReturnType<typeof mount>;
async function visible(view: View, owner: string) {
  for (const suffix of ["token", "role", "audit", "user"]) await within(view.container).findByText(new RegExp(`${owner}-only-${suffix}`));
}
function absent(view: View, owner = "A") {
  expect(within(view.container).queryAllByText(new RegExp(`${owner}-only-`))).toHaveLength(0);
}
async function login(view: View) {
  fireEvent.change(await view.findByLabelText("Username"), { target: { value: "B" } });
  fireEvent.change(view.getByLabelText("Password"), { target: { value: "password" } });
  fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
  await waitFor(() => expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(b));
  await view.findByText("Signed in.");
  await waitFor(() => expect(view.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false));
}
afterEach(() => { vi.unstubAllGlobals(); clearCsrfToken(); notifyManager.setScheduler((callback) => setTimeout(callback, 0)); });

function heldSession(boundary: "response" | "body", evidence: SessionResponse) {
  const response = deferred<Response>(); const body = deferred<SessionResponse>(); const started = deferred<void>();
  return {
    started: started.promise,
    read: async () => {
      if (boundary === "response") { started.resolve(); return response.promise; }
      const result = Response.json({});
      vi.spyOn(result, "json").mockImplementation(() => { started.resolve(); return body.promise; });
      return result;
    },
    release: () => { response.resolve(Response.json(evidence)); body.resolve(evidence); },
  };
}

it("refuses G2's superseded B token while the all-Admin G1 and Mint replacement observation remains pending", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  let label = view.getByPlaceholderText("label"); let subject = view.getByPlaceholderText("subject");
  const signOut = view.getByRole("button", { name: "Sign out" });
  fireEvent.change(label, { target: { value: "Keep mint" } });
  fireEvent.change(subject, { target: { value: "G1" } });
  const g1 = deferred<Response>(); const mint = deferred<Response>(); const r2 = deferred<Response>();
  const r1 = heldSession("body", b); const r2Started = deferred<void>();
  const posts: string[] = []; let sessions = 0;
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).includes("/admin/") && init?.method === "POST") {
      const identifier = String(input).endsWith("/roles") ? JSON.parse(String(init.body)).external_id : "Mint";
      posts.push(identifier);
      return identifier === "G1" ? g1.promise : identifier === "Mint" ? mint.promise : new Response(null, { status: 204 });
    }
    return original(input, init);
  });
  let doneG1!: Promise<void>; let doneMint!: Promise<void>; let doneG2: Promise<void> | undefined;
  act(() => { doneG1 = tokenAction(view.getByRole("button", { name: "Grant" }))(); });
  await waitFor(() => expect(posts).toEqual(["G1"]));
  act(() => { doneMint = tokenAction(view.getByRole("button", { name: "Mint" }))(); });
  try {
    await waitFor(() => expect(posts).toEqual(["G1", "Mint"]));
    const oldSubject = subject; const oldLabel = label;
    await act(async () => { await view.router.navigate({ to: "/" }); });
    expect(view.container.querySelector("[data-pb-admin]")).toBeNull();
    expect(view.getByRole("button", { name: "Sign out" })).toBe(signOut);
    await act(async () => { await view.router.navigate({ to: "/admin" }); }); await visible(view, "A");
    label = view.getByPlaceholderText("label"); subject = view.getByPlaceholderText("subject");
    expect(subject).not.toBe(oldSubject); expect(label).not.toBe(oldLabel);
    expect(view.getByRole("button", { name: "Sign out" })).toBe(signOut);
    fireEvent.change(label, { target: { value: "Keep remounted mint" } });
    f.setCurrent(b);
    f.setSession(async () => ++sessions === 1 ? r1.read() : (r2Started.resolve(), r2.promise));
    await act(async () => { g1.resolve(Response.json({ error: { code: "csrf_failed" } }, { status: 403 })); await r1.started; });
    expect(view.getByRole("button", { name: "Grant" })).toHaveProperty("disabled", false);
    fireEvent.change(subject, { target: { value: "G2" } });
    act(() => { doneG2 = tokenAction(view.getByRole("button", { name: "Grant" }))(); });
    await act(async () => { mint.resolve(Response.json({ error: { code: "csrf_failed" } }, { status: 403 })); await r2Started.promise; });
    expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(a);
    expect(view.getByRole("button", { name: "Grant" })).toHaveProperty("disabled", true);
    const reads = f.reads.length;
    await act(async () => { r1.release(); await Promise.all([doneG1, doneG2]); });
    // R2 must still be pending: publishing B first would retire A and conceal the unwanted G2 send.
    expect(posts).toEqual(["G1", "Mint"]);
    expect(view.container.querySelector("[data-pb-admin-roles] .text-broken")?.textContent)
      .toBe("Could not verify sign-in state. Check the action's outcome before trying again.");
    expect(f.reads).toHaveLength(reads); expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(a);
    expect(view.getByPlaceholderText("subject")).toBe(subject); expect(subject).toHaveProperty("value", "G2");
    expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep remounted mint");
    expect(view.container.querySelector("[data-pb-minted-token]")).toBeNull();
  } finally {
    await act(async () => {
      g1.resolve(Response.json({ error: { code: "csrf_failed" } }, { status: 403 }));
      mint.resolve(Response.json({ error: { code: "csrf_failed" } }, { status: 403 }));
      r1.release(); r2.resolve(Response.json(b)); await Promise.all([doneG1, doneMint, doneG2]);
    });
  }
  expect(posts).toEqual(["G1", "Mint"]);
  f.setSession(async () => Response.json(b));
  fireEvent.click(view.getByRole("button", { name: "Retry session" })); await visible(view, "B");
  expect(posts).toEqual(["G1", "Mint"]);
  fireEvent.click(view.getByRole("button", { name: "Grant" }));
  await waitFor(() => expect(posts).toEqual(["G1", "Mint", "G2"]));
  await waitFor(() => expect(subject).toHaveProperty("value", ""));
});

it.each((["initial", "retry"] as const).flatMap((phase) => (["Mint", "Revoke", "Grant"] as const).flatMap((action) =>
  (["response", "body"] as const).map((boundary) => [phase, action, boundary] as const))))(
  "refuses %s %s with a superseded token at the %s boundary while an ordinary PUT refresh is pending", async (phase, action, boundary) => {
  const f = fixture(); const putResponse = deferred<Response>(); const putSent = deferred<void>();
  const firstPost = deferred<Response>(); const r2 = deferred<Response>(); const r2Started = deferred<void>();
  const evidence = phase === "initial" ? b : a;
  const r1 = heldSession(boundary, evidence);
  let posts = 0; let puts = 0; let sessions = 0;
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (init?.method === "PUT") { puts++; putSent.resolve(); return puts === 1 ? putResponse.promise : Response.json({ content_hash: "saved" }); }
    if (String(input).includes("/admin/") && init?.method === "POST") {
      posts++;
      if (phase === "retry" && posts === 1) return firstPost.promise;
      return action === "Mint" ? Response.json({ plaintext: "explicit-current-secret" }, { status: 201 }) : new Response(null, { status: 204 });
    }
    return original(input, init);
  });
  const ordinary = putPageRaw("ordinary-pending-page", "docs", "Keep ordinary write", "sha256:base");
  await putSent.promise;
  const view = mount(f.client); await visible(view, "A");
  const label = view.getByPlaceholderText("label"); const subject = view.getByPlaceholderText("subject");
  fireEvent.change(label, { target: { value: "Keep action label" } });
  fireEvent.change(subject, { target: { value: "Keep action subject" } });
  f.setSession(async () => {
    sessions++;
    if (phase === "retry" && sessions === 1) return Response.json(a);
    if (sessions === (phase === "retry" ? 2 : 1)) return r1.read();
    r2Started.resolve(); return r2.promise;
  });
  let done!: Promise<void>;
  act(() => { done = tokenAction(view.getByRole("button", { name: action }))(); });
  try {
    if (phase === "retry") {
      await waitFor(() => expect(posts).toBe(1));
      await act(async () => { firstPost.resolve(Response.json({ error: { code: "csrf_failed" } }, { status: 403 })); });
    }
    await r1.started;
    await act(async () => { putResponse.resolve(Response.json({ error: { code: "csrf_failed" } }, { status: 403 })); await r2Started.promise; });
    const reads = f.reads.length;
    await act(async () => { r1.release(); await done; });
    // The retry has an initial published A receipt; only its refreshed token observation is missing.
    expect(posts).toBe(phase === "initial" ? 0 : 1);
    expect(puts).toBe(1);
    expect(view.container.querySelector(action === "Grant" ? "[data-pb-admin-roles] .text-broken" : "[data-pb-admin-tokens] .text-broken")?.textContent)
      .toBe("Could not verify sign-in state. Check the action's outcome before trying again.");
    expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(a); expect(f.reads).toHaveLength(reads);
    expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep action label");
    expect(view.getByPlaceholderText("subject")).toBe(subject); expect(subject).toHaveProperty("value", "Keep action subject");
    expect(view.container.querySelector("[data-pb-minted-token]")).toBeNull();
  } finally {
    await act(async () => {
      firstPost.resolve(Response.json({ error: { code: "csrf_failed" } }, { status: 403 }));
      putResponse.resolve(Response.json({ error: { code: "csrf_failed" } }, { status: 403 }));
      r1.release(); r2.resolve(Response.json(evidence)); await Promise.all([ordinary, done]);
    });
  }
  expect(posts).toBe(phase === "initial" ? 0 : 1);
  f.setCurrent(evidence); f.setSession(async () => Response.json(evidence));
  if (phase === "initial") { fireEvent.click(view.getByRole("button", { name: "Retry session" })); await visible(view, "B"); }
  else { await visible(view, "A"); expect(view.queryByRole("button", { name: "Retry session" })).toBeNull(); }
  expect(posts).toBe(phase === "initial" ? 0 : 1);
  fireEvent.click(view.getByRole("button", { name: action }));
  await waitFor(() => expect(posts).toBe(phase === "initial" ? 1 : 2));
  if (action === "Mint") await view.findByText(/explicit-current-secret/);
  if (action === "Grant") await waitFor(() => expect(subject).toHaveProperty("value", ""));
  await waitFor(() => expect(f.client.isFetching({ queryKey: ["admin"] })).toBe(0));
});

// Retain the actual rendered handler to exercise callbacks before React commits or after retirement.
// This deliberately bypasses DOM disabled dispatch, without replacing any production transport/guard.
function tokenAction(button: HTMLElement): () => Promise<void> {
  const props = Object.entries(button).find(([key]) => key.startsWith("__reactProps$"))?.[1];
  if (typeof props?.onClick !== "function") throw new Error("Rendered React onClick representation changed");
  return props.onClick;
}

it.each([["Mint", "Mint"], ["Mint", "Revoke"], ["Revoke", "Mint"]])(
  "keeps the first held %s attempt when %s is invoked before React commits", async (first, second) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const held = deferred<Response>(); const posts: { url: string; body: unknown }[] = [];
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).includes("/admin/tokens") && init?.method === "POST") {
      posts.push({ url: String(input), body: init.body ? JSON.parse(String(init.body)) : null });
      return held.promise;
    }
    return original(input, init);
  });
  const label = view.getByPlaceholderText("label");
  fireEvent.change(label, { target: { value: "Submitted label" } });
  const invokeFirst = tokenAction(view.getByRole("button", { name: first }));
  const invokeSecond = tokenAction(view.getByRole("button", { name: second }));
  let firstDone!: Promise<void>; let secondDone!: Promise<void>; let overlapDone: Promise<void> | undefined;
  act(() => { firstDone = invokeFirst(); secondDone = invokeSecond(); });
  try {
    await waitFor(() => expect(posts.length).toBeGreaterThan(0));
    await act(async () => { overlapDone = invokeSecond(); await new Promise((done) => setTimeout(done, 0)); });
    expect(posts).toHaveLength(1);
    expect(view.getByRole("button", { name: "Mint" })).toHaveProperty("disabled", true);
    expect(view.getByRole("button", { name: "Revoke" })).toHaveProperty("disabled", true);
    fireEvent.change(label, { target: { value: "Next label" } });
    fireEvent.change(view.container.querySelector("[data-pb-token-mode]")!, { target: { value: "commit" } });
    await act(async () => { await f.client.refetchQueries({ queryKey: sessionQuery.queryKey }); });
    await act(async () => { await invokeSecond(); });
    expect(posts).toHaveLength(1);
    expect(view.getByRole("button", { name: "Mint" })).toHaveProperty("disabled", true);
  } finally {
    await act(async () => { held.resolve(Response.json({ plaintext: "original-held-secret" }, { status: 201 })); await Promise.all([firstDone, secondDone, overlapDone]); });
  }
  expect(label).toHaveProperty("value", "Next label");
  expect(view.container.querySelector("[data-pb-token-mode]")).toHaveProperty("value", "commit");
  expect(view.getByRole("button", { name: "Mint" })).toHaveProperty("disabled", false);
  if (first === "Mint") {
    expect(posts[0].body).toEqual({ label: "Submitted label", mode: "read-only" });
    expect(view.getAllByText(/original-held-secret/)).toHaveLength(1);
  } else expect(view.queryByText(/original-held-secret/)).toBeNull();
});

it.each([
  ["failed verification", "Mint"], ["failed verification", "Grant"],
  ["uncertain logout", "Mint"], ["uncertain logout", "Grant"],
])("refuses Admin writes after %s for %s until explicit verification", async (failure, action) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const label = view.getByPlaceholderText("label"); const subject = view.getByPlaceholderText("subject");
  fireEvent.change(label, { target: { value: "Keep unverified label" } });
  fireEvent.change(subject, { target: { value: "Keep unverified subject" } });
  if (failure === "failed verification") {
    f.setSession(async () => new Response(null, { status: 503 }));
    await act(async () => { await f.client.refetchQueries({ queryKey: sessionQuery.queryKey }); });
    await view.findByText(/cached session could not be verified/);
  } else {
    f.setLogout(async () => { throw new TypeError("uncertain logout"); });
    fireEvent.click(view.getByRole("button", { name: "Sign out" }));
    await view.findByText(/Sign-out could not be confirmed/);
  }
  f.setSession(async () => Response.json(a));
  const count = f.reads.length;
  await act(async () => { fireEvent.click(view.getByRole("button", { name: action })); });
  expect(f.mutations).toHaveLength(0);
  const panel = view.container.querySelector(action === "Mint" ? "[data-pb-admin-tokens]" : "[data-pb-admin-roles]")!;
  expect((await within(panel as HTMLElement).findByRole("alert")).textContent)
    .toBe("Sign-in state changed or is being updated. Check the action's outcome before trying again.");
  expect(f.mutations).toHaveLength(0); expect(f.reads).toHaveLength(count); absent(view);
  expect(view.queryByText(/Copy this now/)).toBeNull();
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep unverified label");
  expect(view.getByPlaceholderText("subject")).toBe(subject); expect(subject).toHaveProperty("value", "Keep unverified subject");
  fireEvent.click(view.getByRole("button", { name: "Retry session" })); await visible(view, "A");
  expect(f.mutations).toHaveLength(0);
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => String(input).endsWith("/admin/tokens") && init?.method === "POST" ?
    Response.json({ plaintext: "explicitly-reattempted-secret" }, { status: 201 }) : original(input, init));
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await view.findByText(/explicitly-reattempted-secret/);
  fireEvent.click(view.getByRole("button", { name: "Grant" }));
  await waitFor(() => expect(subject).toHaveProperty("value", ""));
  fireEvent.click(view.getByRole("button", { name: "Revoke" }));
  await waitFor(() => expect(f.mutations.some((url) => url.endsWith("/revoke"))).toBe(true));
});

it.each(["success", "server failure", "local refusal"])("lets B own a new token action while A is held, fencing A's late %s and stale callbacks", async (outcome) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const heldA = deferred<Response>(); const heldB = deferred<Response>(); let posts = 0;
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/tokens") && init?.method === "POST") {
      posts++;
      return posts === 1 ? heldA.promise : posts === 2 ? heldB.promise : Response.json({ plaintext: "B-sequential-secret" }, { status: 201 });
    }
    return original(input, init);
  });
  const oldMint = tokenAction(view.getByRole("button", { name: "Mint" }));
  const oldRevoke = tokenAction(view.getByRole("button", { name: "Revoke" }));
  const label = view.getByPlaceholderText("label");
  fireEvent.change(label, { target: { value: "A label" } });
  let doneA!: Promise<void>; let doneB: Promise<void> | undefined;
  act(() => { doneA = oldMint(); });
  try {
    await waitFor(() => expect(posts).toBe(1));
    fireEvent.click(view.getByRole("button", { name: "Sign out" }));
    await login(view); await visible(view, "B");
    expect(view.getByRole("button", { name: "Mint" })).toHaveProperty("disabled", false);
    fireEvent.change(label, { target: { value: "B submitted label" } });
    const mintB = tokenAction(view.getByRole("button", { name: "Mint" }));
    act(() => { doneB = mintB(); });
    await waitFor(() => expect(posts).toBe(2));
    fireEvent.change(label, { target: { value: "B next label" } });
    const reads = f.reads.length;
    await act(async () => {
      heldA.resolve(outcome === "success" ? Response.json({ plaintext: "A-retired-secret" }, { status: 201 }) :
        Response.json({ error: { code: outcome === "local refusal" ? "csrf_failed" : "unavailable", message: "A old failure" } }, { status: outcome === "local refusal" ? 403 : 503 }));
      await doneA;
      await oldMint(); await oldRevoke(); await mintB();
    });
    expect(posts).toBe(2); expect(f.reads).toHaveLength(reads);
    expect(view.queryByText(/A-retired-secret|A old failure|Sign-in state changed/)).toBeNull();
    expect(view.getByRole("button", { name: "Mint" })).toHaveProperty("disabled", true);
    expect(view.getByRole("button", { name: "Revoke" })).toHaveProperty("disabled", true);
    expect(label).toHaveProperty("value", "B next label");
  } finally {
    await act(async () => {
      heldA.resolve(Response.json({ plaintext: "A-retired-secret" }, { status: 201 }));
      heldB.resolve(Response.json({ plaintext: "B-current-secret" }, { status: 201 }));
      await Promise.all([doneA, doneB]);
    });
  }
  expect(view.getAllByText(/B-current-secret/)).toHaveLength(1);
  expect(label).toHaveProperty("value", "B next label");
  expect(view.getByRole("button", { name: "Mint" })).toHaveProperty("disabled", false);
  await act(async () => { await oldMint(); await oldRevoke(); });
  expect(posts).toBe(2); expect(view.queryByText(/Sign-in state changed/)).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await view.findByText(/B-sequential-secret/);
  await waitFor(() => expect(view.getByRole("button", { name: "Mint" })).toHaveProperty("disabled", false));
  expect(posts).toBe(3); expect(label).toHaveProperty("value", "");
});

it("refuses old token callbacks before a replacement epoch renders without issuing a POST", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const mint = tokenAction(view.getByRole("button", { name: "Mint" }));
  const revoke = tokenAction(view.getByRole("button", { name: "Revoke" }));
  await act(async () => { f.client.setQueryData(sessionQuery.queryKey, b); await mint(); await revoke(); });
  expect(f.mutations).toEqual([]);
  await view.findByText("Sign-in state changed or is being updated. Check the action's outcome before trying again.");
});

it.each(["network", "server"])("releases the token lease after a %s failure for an explicit retry", async (failure) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A"); let posts = 0;
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/tokens") && init?.method === "POST") {
      if (++posts > 1) return Response.json({ plaintext: "retried-secret" }, { status: 201 });
      if (failure === "network") throw new TypeError("connection lost");
      return Response.json({ error: { code: "unavailable", message: "Mint unavailable" } }, { status: 503 });
    }
    return original(input, init);
  });
  fireEvent.change(view.getByPlaceholderText("label"), { target: { value: "Retry label" } });
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await view.findByText(failure === "network" ? "Request failed." : "Mint unavailable");
  expect(view.getByRole("button", { name: "Mint" })).toHaveProperty("disabled", false);
  expect(view.getByPlaceholderText("label")).toHaveProperty("value", "Retry label");
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await view.findByText(/retried-secret/); expect(posts).toBe(2);
});

it("holds token ownership through refetch completion and releases it after a failed refetch", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A"); let posts = 0; let refreshing = false;
  const held = deferred<Response>();
  f.setRead(async (name) => { if (name === "tokens") { refreshing = true; return held.promise; } return Response.json(rows("A")[name]); });
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/tokens") && init?.method === "POST") { posts++; return Response.json({ plaintext: "refetch-held-secret" }, { status: 201 }); }
    return original(input, init);
  });
  const mint = tokenAction(view.getByRole("button", { name: "Mint" }));
  let done!: Promise<void>; act(() => { done = mint(); });
  try {
    await waitFor(() => expect(refreshing).toBe(true));
    await view.findByText(/refetch-held-secret/);
    await act(async () => { await mint(); });
    expect(posts).toBe(1); expect(view.getByRole("button", { name: "Mint" })).toHaveProperty("disabled", true);
  } finally {
    await act(async () => { held.resolve(Response.json({ error: { code: "unavailable", message: "List unavailable" } }, { status: 503 })); await done; });
  }
  expect(view.getByRole("button", { name: "Mint" })).toHaveProperty("disabled", false);
  expect(view.getByText(/refetch-held-secret/)).toBeTruthy();
  f.setRead(async (name) => Response.json(rows("A")[name]));
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await waitFor(() => expect(posts).toBe(2));
});

it("does not publish or refetch a held mint after the Admin form unmounts", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const held = deferred<Response>(); let posts = 0;
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/tokens") && init?.method === "POST") { posts++; return held.promise; }
    return original(input, init);
  });
  const mint = tokenAction(view.getByRole("button", { name: "Mint" }));
  let done!: Promise<void>; act(() => { done = mint(); });
  let reads = f.reads.length;
  try { await waitFor(() => expect(posts).toBe(1)); reads = f.reads.length; view.unmount(); }
  finally { await act(async () => { held.resolve(Response.json({ plaintext: "unmounted-secret" }, { status: 201 })); await done; }); }
  expect(f.reads).toHaveLength(reads);
  await act(async () => { await mint(); });
  expect(posts).toBe(1); expect(f.reads).toHaveLength(reads);
  expect(view.container.querySelector("[data-pb-minted-token]")).toBeNull();
});

it("refuses a retained Revoke handler when local cache retirement precedes React rendering", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const revoke = view.getByRole("button", { name: "Revoke" });
  await act(async () => {
    f.client.setQueryData(sessionQuery.queryKey, out);
    fireEvent.click(revoke);
  });
  expect(f.mutations).toHaveLength(0);
  await waitFor(() => expect(view.container.querySelector("[data-pb-admin-tokens] .text-broken")?.textContent)
    .toBe("Sign-in state changed or is being updated. Check the action's outcome before trying again."));
  expect(f.mutations).toHaveLength(0);
});

it.each(["Mint", "Revoke", "Grant"].flatMap((action) => ["response", "body"].flatMap((delay) =>
  ["other user", "anonymous", "non-ok"].map((change) => [action, delay, change] as const))))(
  "refuses %s first send after held %s observes %s", async (action, delay, change) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const label = view.getByPlaceholderText("label"); fireEvent.change(label, { target: { value: "Keep held admission draft" } });
  const held = deferred<Response>(); const body = deferred<SessionResponse | null>(); let waiting = false; let observations = 0;
  const evidence = change === "other user" ? b : change === "anonymous" ? out : null;
  f.setSession(async () => {
    observations++;
    if (delay === "response") { waiting = true; return held.promise; }
    const response = Response.json({});
    vi.spyOn(response, "json").mockImplementation(() => { waiting = true; return body.promise; });
    return response;
  });
  fireEvent.click(view.getByRole("button", { name: action }));
  try {
    await waitFor(() => expect(waiting).toBe(true));
    expect(f.mutations).toHaveLength(0);
  } finally {
    await act(async () => {
      held.resolve(evidence ? Response.json(evidence) : new Response(null, { status: 503 })); body.resolve(evidence);
    });
  }
  expect(f.mutations).toHaveLength(0);
  await view.findByText(change === "non-ok"
    ? "Could not verify sign-in state. Check the action's outcome before trying again."
    : "Sign-in state changed or is being updated. Check the action's outcome before trying again.");
  expect(observations).toBe(1); expect(view.queryByText(/Copy this now/)).toBeNull();
  expect(view.getByRole("button", { name: "Retry session" })).toBeTruthy();
  absent(view); expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep held admission draft");
});

it.each(["Mint", "Revoke", "Grant"])("refuses %s retry after independent retirement despite a same-session forced refresh", async (action) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const held = deferred<SessionResponse>(); let sessions = 0; let waiting = false; let sends = 0;
  f.setSession(async () => {
    if (++sessions === 1) return Response.json(a);
    const response = Response.json(a);
    vi.spyOn(response, "json").mockImplementation(() => { waiting = true; return held.promise; });
    return response;
  });
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).includes("/admin/") && init?.method === "POST") {
      sends++; return sends === 1 ? Response.json({ error: { code: "csrf_failed" } }, { status: 403 }) : new Response(null, { status: 204 });
    }
    return original(input, init);
  });
  fireEvent.click(view.getByRole("button", { name: action }));
  try {
    await waitFor(() => expect(waiting).toBe(true));
    expect(sends).toBe(1);
    await act(async () => { f.client.setQueryData(sessionQuery.queryKey, out); });
  } finally {
    await act(async () => held.resolve(a));
  }
  expect(sends).toBe(1);
  expect(view.queryByText(/Copy this now/)).toBeNull(); absent(view);
});

const transportChanges = ["other user", "builtin replacement", "anonymous", "non-ok", "network", "missing", "malformed", "missing builtin token", "bad json"] as const;
type TransportChange = typeof transportChanges[number];
async function changedSession(change: TransportChange): Promise<Response> {
  if (change === "network") throw new TypeError("lost verification");
  if (change === "non-ok") return new Response(null, { status: 503 });
  if (change === "bad json") return new Response("broken json");
  return Response.json(change === "other user" ? b : change === "builtin replacement" ? { ...a, csrf_token: "new-builtin-session" } :
    change === "anonymous" ? out : change === "missing" ? {} : change === "malformed" ? { ...a, authenticated: "yes" } : { ...a, csrf_token: null });
}
it.each(transportChanges.flatMap((change) => ["displayed", "held"].map((mint) => [mint, change] as const)))(
  "retires populated A rows and %s plaintext when real CSRF refresh observes %s", async (mint, change) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const label = view.getByPlaceholderText("label"); const subject = view.getByPlaceholderText("subject");
  const pending = deferred<Response>(); let mints = 0; let grants = 0;
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/tokens") && init?.method === "POST") { mints++; return pending.promise; }
    if (String(input).endsWith("/admin/roles") && init?.method === "POST") {
      grants++; return Response.json({ error: { code: "csrf_failed", message: "stale" } }, { status: 403 });
    }
    return original(input, init);
  });
  fireEvent.change(label, { target: { value: "Keep mint draft" } });
  fireEvent.change(subject, { target: { value: "Keep grant draft" } });
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await waitFor(() => expect(mints).toBe(1));
  if (mint === "displayed") {
    await act(async () => pending.resolve(Response.json({ plaintext: "A-visible-secret" }, { status: 201 })));
    await view.findByText(/A-visible-secret/);
    fireEvent.change(label, { target: { value: "Keep mint draft" } });
  }
  await waitFor(() => expect(f.client.isFetching({ queryKey: ["admin"] })).toBe(0));
  // Only the transport observes the cookie replacement; QueryClient deliberately retains A.
  f.setSession(() => changedSession(change));
  fireEvent.click(view.getByRole("button", { name: "Grant" }));
  await view.findByText(change === "other user" || change === "builtin replacement" || change === "anonymous"
    ? "Sign-in state changed or is being updated. Check the action's outcome before trying again."
    : "Could not verify sign-in state. Check the action's outcome before trying again.");
  const reads = f.reads.length;
  await act(async () => pending.resolve(Response.json({ plaintext: "A-late-secret" }, { status: 201 })));
  expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(a);
  absent(view);
  expect(view.container.querySelector("[data-pb-minted-token]")).toBeNull();
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep mint draft");
  expect(view.getByPlaceholderText("subject")).toBe(subject); expect(subject).toHaveProperty("value", "Keep grant draft");
  expect(grants).toBe(1); expect(mints).toBe(1); expect(f.reads).toHaveLength(reads);
  f.setSession(async () => Response.json(b)); f.setRead(async (name) => Response.json(rows("B")[name]));
  fireEvent.click(view.getByRole("button", { name: "Retry session" }));
  await visible(view, "B"); absent(view);
  expect(view.container.querySelector("[data-pb-minted-token]")).toBeNull();
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep mint draft");
  expect(subject).toHaveProperty("value", "Keep grant draft");
});

it.each(["other user", "non-ok", "malformed", "missing builtin token"] as const)("refuses a privileged first send when initial cache-miss %s retires authority", async (change) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const label = view.getByPlaceholderText("label"); fireEvent.change(label, { target: { value: "Keep first-send draft" } });
  let sends = 0;
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/session")) return changedSession(change);
    if (String(input).endsWith("/admin/tokens") && init?.method === "POST") {
      sends++; return Response.json({ plaintext: "first-send-retired-secret" }, { status: 201 });
    }
    return original(input, init);
  });
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await view.findByText(change === "other user" ? "Sign-in state changed or is being updated. Check the action's outcome before trying again." : "Could not verify sign-in state. Check the action's outcome before trying again.");
  absent(view); expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(a);
  expect(view.queryByText(/first-send-retired-secret/)).toBeNull();
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep first-send draft");
  expect(f.reads).toHaveLength(4); expect(sends).toBe(0);
});

it.each(["response", "body"])("rejects an older QueryClient session %s released after newer explicit recovery", async (delay) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const label = view.getByPlaceholderText("label"); fireEvent.change(label, { target: { value: "Keep verification draft" } });
  const response = deferred<Response>(); const body = deferred<SessionResponse>(); let started = false;
  f.setSession(async () => {
    started = true;
    if (delay === "response") return response.promise;
    const old = Response.json(a); vi.spyOn(old, "json").mockReturnValue(body.promise); return old;
  });
  let old!: Promise<void>;
  act(() => { old = f.client.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  await waitFor(() => expect(started).toBe(true));
  f.setSession(async () => Response.json(b));
  await act(async () => { await csrfToken(true); });
  absent(view);
  try {
    f.setRead(async (name) => Response.json(rows("B")[name]));
    fireEvent.click(view.getByRole("button", { name: "Retry session" }));
    await visible(view, "B"); absent(view);
  } finally {
    await act(async () => { response.resolve(Response.json(a)); body.resolve(a); await old; });
  }
  await visible(view, "B"); absent(view); expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(b);
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep verification draft");
});

it.each(["clear", "force", "local transition"].flatMap((supersede) => ["old A", "old unknown"].map((oldEvidence) => [supersede, oldEvidence])))(
  "ignores a superseded CSRF completion after %s and newer verified recovery: %s", async (supersede, oldEvidence) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const draft = view.getByPlaceholderText("label"); fireEvent.change(draft, { target: { value: "Keep original B control draft" } });
  const held = deferred<Response>(); let started = false;
  f.setSession(async () => { started = true; return held.promise; });
  const old = csrfToken();
  try {
    await waitFor(() => expect(started).toBe(true));
    if (supersede === "local transition") {
      f.setSession(async () => Response.json(b));
      fireEvent.click(view.getByRole("button", { name: "Sign out" }));
      await waitFor(() => expect(vi.mocked(fetch).mock.calls.filter(([input]) => String(input).endsWith("/logout"))).toHaveLength(1));
      const send = vi.mocked(fetch).mock.calls.find(([input]) => String(input).endsWith("/logout"))!;
      expect(new Headers(send[1]?.headers).get("X-CSRF-Token")).toBe("B-token");
      await view.findByRole("form", { name: "Sign in" });
      expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(out);
      expect(view.getByPlaceholderText("label")).toBe(draft); expect(draft).toHaveProperty("value", "Keep original B control draft");
      await login(view);
    } else {
      if (supersede === "clear") clearCsrfToken();
      f.setSession(async () => Response.json(b));
      await act(async () => { await csrfToken(supersede === "force"); });
      fireEvent.click(view.getByRole("button", { name: "Retry session" }));
    }
    f.setRead(async (name) => Response.json(rows("B")[name]));
    await visible(view, "B");
    const reads = f.reads.length;
    await act(async () => { held.resolve(Response.json(oldEvidence === "old A" ? a : {})); await old; });
    await visible(view, "B"); absent(view); expect(f.reads).toHaveLength(reads);
    expect(view.queryByRole("button", { name: "Retry session" })).toBeNull();
    expect(view.getByPlaceholderText("label")).toBe(draft); expect(draft).toHaveProperty("value", "Keep original B control draft");
  } finally {
    await act(async () => { held.resolve(Response.json(oldEvidence === "old A" ? a : {})); await old; });
    view.unmount(); f.client.clear();
  }
});

it("retires every mounted realm owner on real transport evidence while direct cache changes remain client-local", async () => {
  const f = fixture(); const first = mount(f.client); await visible(first, "A");
  const secondClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  secondClient.setQueryData(sessionQuery.queryKey, a); secondClient.setQueryData(treeQuery.queryKey, tree);
  const second = mount(secondClient); await visible(second, "A");
  await act(async () => { f.client.setQueryData(sessionQuery.queryKey, out); });
  absent(first); await visible(second, "A");
  f.setSession(async () => Response.json(b));
  await act(async () => { await csrfToken(true); });
  absent(first); absent(second);
  expect(secondClient.getQueryData(sessionQuery.queryKey)).toEqual(a);
  expect(within(second.container).getByRole("button", { name: "Retry session" })).toBeTruthy();
});

it("requires new verification when a detached owner missed transport observations", async () => {
  const f = fixture(); const first = mount(f.client); await visible(first, "A"); first.unmount();
  f.setSession(async () => Response.json(b));
  await csrfToken(true);
  const second = mount(f.client); absent(second);
  f.setRead(async (name) => Response.json(rows("B")[name]));
  fireEvent.click(await within(second.container).findByRole("button", { name: "Retry session" }));
  await visible(second, "B"); absent(second);
});

it.each([false, true])("reconciles detached fresh verification only without missed pre-read evidence (missed: %s)", async (missed) => {
  const f = fixture(); const first = mount(f.client); await visible(first, "A"); first.unmount();
  if (missed) {
    f.setCurrent(b);
    f.setSession(async () => Response.json(b));
    await csrfToken(true);
  }
  await f.client.fetchQuery({ ...sessionQuery, staleTime: 0 });
  const second = mount(f.client);
  if (missed) {
    await within(second.container).findByRole("button", { name: "Retry session" });
    expect(within(second.container).queryByText("Signed in.")).toBeNull();
    absent(second); absent(second, "B");
    fireEvent.click(within(second.container).getByRole("button", { name: "Retry session" }));
    await visible(second, "B");
    await within(second.container).findByText("Signed in.");
  } else {
    await within(second.container).findByText("Signed in.");
    await visible(second, "A");
    expect(within(second.container).queryByRole("button", { name: "Retry session" })).toBeNull();
  }
});

it("does not publish sign-in success when accepted login verifies an anonymous session", async () => {
  const f = fixture(out); const view = mount(f.client);
  f.setLogin(async () => Response.json({}));
  const username = await view.findByLabelText("Username"); const password = view.getByLabelText("Password");
  const label = view.getByPlaceholderText("label"); fireEvent.change(label, { target: { value: "Keep login draft" } });
  fireEvent.change(username, { target: { value: "B" } }); fireEvent.change(password, { target: { value: "password" } });
  fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
  await waitFor(() => expect(view.getByRole("button", { name: "Sign in" })).toHaveProperty("disabled", false));
  expect(view.queryByText("Signed in. Your open drafts are still here.")).toBeNull();
  expect(view.getByRole("alert").textContent).toContain("Sign-in was accepted, but your signed-in session could not be confirmed. Retry session to check access.");
  expect(view.getAllByRole("alert")).toHaveLength(1); expect(view.getAllByRole("button", { name: "Retry session" })).toHaveLength(1);
  expect(view.getByLabelText("Username")).toBe(username); expect(username).toHaveProperty("value", "B");
  expect(view.getByLabelText("Password")).toBe(password); expect(password).toHaveProperty("value", "");
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep login draft");
  absent(view); expect(f.reads).toHaveLength(0);
  fireEvent.click(view.getByRole("button", { name: "Retry session" }));
  await waitFor(() => expect(view.queryByRole("alert")).toBeNull());
  expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(out); expect(f.reads).toHaveLength(0);
});

it("hides signed-in status after a refetch observes another authenticated identity until explicit verification", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  let authority!: ReturnType<typeof useAdminReadLifetime>;
  function Probe() { authority = useAdminReadLifetime(); return null; }
  const probe = render(<QueryClientProvider client={f.client}><Probe /></QueryClientProvider>);
  try {
    f.setCurrent(b); f.setSession(async () => Response.json(b));
    await act(async () => { await f.client.refetchQueries({ queryKey: sessionQuery.queryKey }); });
    await view.findByRole("button", { name: "Retry session" });
    expect(f.client.getQueryData<SessionResponse>(sessionQuery.queryKey)?.authenticated).toBe(true);
    expect(authority.uncertain).toBe(true); expect(authority.ready).toBe(false);
    expect(view.queryByText("Signed in.")).toBeNull();
    expect(view.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false);
    expect(view.getByText(/Signing out keeps loaded content and drafts visible/)).toBeTruthy();
    absent(view); absent(view, "B");
    f.setRead(async (name) => Response.json(rows("B")[name]));
    fireEvent.click(view.getByRole("button", { name: "Retry session" }));
    await visible(view, "B");
    await view.findByText("Signed in.");
    expect(authority.uncertain).toBe(false); expect(f.mutations).toEqual([]);
  } finally { probe.unmount(); view.unmount(); f.client.clear(); }
});

it("shares a real QueryClient session observation with other realm owners while verifying its own fresh read", async () => {
  const f = fixture(); const first = mount(f.client); await visible(first, "A");
  const secondClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  secondClient.setQueryData(sessionQuery.queryKey, a); secondClient.setQueryData(treeQuery.queryKey, tree);
  const second = mount(secondClient); await visible(second, "A");
  f.setSession(async () => Response.json(b)); f.setRead(async (name) => Response.json(rows("B")[name]));
  await act(async () => { await f.client.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  absent(first); absent(second);
  fireEvent.click(await within(first.container).findByRole("button", { name: "Retry session" }));
  await visible(first, "B"); absent(first); absent(second);
  expect(secondClient.getQueryData(sessionQuery.queryKey)).toEqual(a);
  expect(within(second.container).getByRole("button", { name: "Retry session" })).toBeTruthy();
});

it("does not accept an already-settling verified object after its read ticket was retired", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  // Exercise the publication gap after the actual session reader returned, before query success delivery.
  const settling = await readSessionForClient(f.client, new AbortController().signal);
  f.setSession(async () => Response.json(b));
  await act(async () => { await csrfToken(true); f.client.setQueryData(sessionQuery.queryKey, settling); });
  absent(view); expect(f.client.getQueryState(sessionQuery.queryKey)?.status).toBe("success");
  expect(view.getByRole("button", { name: "Retry session" })).toBeTruthy();
  f.setRead(async (name) => Response.json(rows("B")[name]));
  fireEvent.click(view.getByRole("button", { name: "Retry session" }));
  await visible(view, "B"); absent(view);
});

it("keeps a failed Retry session closed without replacing its form nodes", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const label = view.getByPlaceholderText("label"); fireEvent.change(label, { target: { value: "Retry draft" } });
  f.setSession(async () => new Response(null, { status: 503 }));
  await act(async () => { await csrfToken(true); });
  fireEvent.click(view.getByRole("button", { name: "Retry session" }));
  await waitFor(() => expect(f.client.isFetching({ queryKey: sessionQuery.queryKey })).toBe(0));
  absent(view); expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Retry draft");
});

it("an older AuthControls refresh finishing successfully cannot confirm a later transport retirement", async () => {
  const f = fixture(out); const view = mount(f.client);
  const held = deferred<string>(); let reads = 0;
  function RecoveringRead() {
    useQuery({ queryKey: ["ordinary-recovery"], retry: false, queryFn: async () => {
      if (++reads === 1) throw new Error("ordinary read unavailable");
      return held.promise;
    } });
    return null;
  }
  const extra = render(<QueryClientProvider client={f.client}><RecoveringRead /></QueryClientProvider>);
  await waitFor(() => expect(f.client.getQueryState(["ordinary-recovery"])?.status).toBe("error"));
  fireEvent.change(await view.findByLabelText("Username"), { target: { value: "B" } });
  fireEvent.change(view.getByLabelText("Password"), { target: { value: "password" } });
  fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
  try {
    await waitFor(() => expect(reads).toBe(2));
    f.setSession(async () => new Response(null, { status: 503 }));
    await act(async () => { await csrfToken(true); });
  } finally {
    await act(async () => held.resolve("recovered ordinary content"));
    await waitFor(() => expect(view.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false));
    extra.unmount();
  }
  await waitFor(() => expect(view.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false));
  expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(b);
  absent(view, "B"); expect(f.reads).toHaveLength(0);
  expect(view.getByRole("button", { name: "Retry session" })).toBeTruthy();
  expect(view.queryByText("Signed in. Your open drafts are still here.")).toBeNull();
});

it("suppresses an old local refusal after an independent retirement and newer verification", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const held = deferred<Response>(); let grants = 0;
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/roles") && init?.method === "POST") { grants++; return held.promise; }
    return original(input, init);
  });
  fireEvent.click(view.getByRole("button", { name: "Grant" })); await waitFor(() => expect(grants).toBe(1));
  f.setSession(async () => Response.json(b)); f.setRead(async (name) => Response.json(rows("B")[name]));
  await act(async () => { await csrfToken(true); });
  fireEvent.click(view.getByRole("button", { name: "Retry session" })); await visible(view, "B");
  await act(async () => held.resolve(Response.json({ error: { code: "csrf_failed", message: "stale" } }, { status: 403 })));
  expect(view.container.querySelector("[data-pb-admin-roles] .text-broken")).toBeNull(); expect(grants).toBe(1);
});

it.each(["builtin", "proxy"])("preserves plaintext, rows and verified retry for ordinary %s transport observations", async (mode) => {
  const f = fixture({ ...a, auth_mode: mode }); const view = mount(f.client);
  await within(view.container).findByText(/A-only-token/);
  let grants = 0;
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/tokens") && init?.method === "POST") return Response.json({ plaintext: "current-principal-secret" }, { status: 201 });
    if (String(input).endsWith("/admin/roles") && init?.method === "POST") {
      return ++grants === 1 ? Response.json({ error: { code: "csrf_failed" } }, { status: 403 }) : new Response(null, { status: 204 });
    }
    return original(input, init);
  });
  fireEvent.click(view.getByRole("button", { name: "Mint" })); await view.findByText(/current-principal-secret/);
  f.setSession(async () => Response.json({ ...a, auth_mode: mode, csrf_token: mode === "proxy" ? "rotated-proxy-token" : a.csrf_token }));
  fireEvent.click(view.getByRole("button", { name: "Grant" })); await waitFor(() => expect(grants).toBe(2));
  expect(view.getByText(/current-principal-secret/)).toBeTruthy();
  expect(view.getByText(/A-only-token/)).toBeTruthy(); expect(view.queryByRole("button", { name: "Retry session" })).toBeNull();
});

it("retires all populated admin rows on real logout/login while retaining input nodes and drafts through denied B reads", async () => {
  const f = fixture(); const view = mount(f.client);
  await visible(view, "A");
  const label = view.getByPlaceholderText("label"); const subject = view.getByPlaceholderText("subject");
  fireEvent.change(label, { target: { value: "Keep label" } });
  fireEvent.change(subject, { target: { value: "Keep subject" } });
  const retained = { text: "Loaded ordinary document" }; f.client.setQueryData(["ordinary-content"], retained);
  const held = deferred<Response>(); f.setRead(() => held.promise);
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  await view.findByRole("form", { name: "Sign in" });
  absent(view);
  await login(view);
  absent(view);
  await act(async () => held.resolve(Response.json({ error: { code: "forbidden", message: "B denied" } }, { status: 403 })));
  await waitFor(() => expect(view.container.querySelectorAll("[data-pb-admin-no-access]")).toHaveLength(4));
  absent(view);
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep label");
  expect(view.getByPlaceholderText("subject")).toBe(subject); expect(subject).toHaveProperty("value", "Keep subject");
  expect(f.client.getQueryData(["ordinary-content"])).toBe(retained);
});

it("retires inactive admin queries across AuthControls transitions and cannot recover A by remounting the same client", async () => {
  const f = fixture(); const view = mount(f.client);
  await visible(view, "A");
  await act(async () => { await view.router.navigate({ to: "/" }); });
  expect(f.client.getQueryCache().findAll({ queryKey: ["admin"], type: "inactive" })).toHaveLength(4);
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  await login(view);
  const held = deferred<Response>(); f.setRead(() => held.promise);
  await act(async () => { await view.router.navigate({ to: "/admin" }); });
  absent(view);
  await act(async () => held.resolve(Response.json({ error: { code: "unauthorized", message: "B denied" } }, { status: 401 })));
  await view.findAllByText("B denied"); absent(view);
  expect(JSON.stringify(f.client.getQueryCache().findAll({ queryKey: ["admin"] }).map((query) => query.state.data))).not.toContain("A-only-");
  view.unmount();
  f.setRead(async (name) => Response.json(rows("B")[name]));
  const again = mount(f.client); absent(again);
  await visible(again, "B"); absent(again);
});

it.each([
  ["response", false], ["body", false], ["response", true], ["body", true],
] as const)("cancels A's held read %s and rejects its late completion (B denied: %s)", async (delay, denied) => {
  const f = fixture();
  const held = deferred<Response>(); const body = deferred<unknown>();
  let parsing = false;
  f.setRead(async (name) => {
    if (name !== "tokens") return Response.json(rows("A")[name]);
    if (delay === "response") return held.promise;
    const response = Response.json({});
    vi.spyOn(response, "json").mockImplementation(() => { parsing = true; return body.promise; });
    return response;
  });
  const view = mount(f.client);
  await waitFor(() => expect(f.reads).toHaveLength(4));
  if (delay === "body") await waitFor(() => expect(parsing).toBe(true));
  const old = f.reads.find((read) => read.name === "tokens")!;
  f.setRead(async (name) => denied ? Response.json({ error: { code: "forbidden", message: "B denied" } }, { status: 403 }) : Response.json(rows("B")[name]));
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  await login(view);
  if (denied) await view.findAllByText("You don't have access to this area."); else await visible(view, "B");
  expect(old.signal.aborted).toBe(true);
  // The fixture deliberately ignores cancellation, including body parsing already in progress.
  await act(async () => { held.resolve(Response.json(rows("A").tokens)); body.resolve(rows("A").tokens); });
  absent(view);
  if (!denied) await visible(view, "B");
  expect(JSON.stringify(f.client.getQueryCache().findAll({ queryKey: ["admin"] }).map((query) => query.state.data))).not.toContain("A-only-");
});

it("uses a new read lifetime for real same-user logout/re-login", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  f.setLogin(async () => { f.setCurrent({ ...a, csrf_token: "new-A-token" }); return Response.json({}); });
  const held = deferred<Response>(); f.setRead(() => held.promise);
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  fireEvent.change(await view.findByLabelText("Username"), { target: { value: "A" } });
  fireEvent.change(view.getByLabelText("Password"), { target: { value: "password" } });
  fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
  await waitFor(() => expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual({ ...a, csrf_token: "new-A-token" }));
  await view.findByText("Signed in."); absent(view);
  await act(async () => held.resolve(Response.json({ error: { code: "forbidden", message: "New A denied" } }, { status: 403 })));
  await view.findAllByText("You don't have access to this area."); absent(view);
});

it.each(["batched logout/login", "external user", "external builtin session", "proxy mode", "off mode"])("retires populated rows on %s without losing a mounted form", async (change) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const label = view.getByPlaceholderText("label"); fireEvent.change(label, { target: { value: "Keep transition draft" } });
  const held = deferred<Response>(); f.setRead(() => held.promise);
  await act(async () => {
    if (change === "batched logout/login") { f.client.setQueryData(sessionQuery.queryKey, out); f.client.setQueryData(sessionQuery.queryKey, a); }
    else f.client.setQueryData(sessionQuery.queryKey, change === "external user" ? b : change === "external builtin session" ? { ...a, csrf_token: "another-A-session" } :
      { ...a, auth_mode: change === "proxy mode" ? "proxy" : "off" });
  });
  absent(view);
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep transition draft");
  if (change === "off mode") {
    expect(f.reads).toHaveLength(4);
  } else {
    const current = f.client.getQueryData<SessionResponse>(sessionQuery.queryKey)!;
    f.setSession(async () => Response.json(current));
    fireEvent.click(view.getByRole("button", { name: "Retry session" }));
    await waitFor(() => expect(f.reads.length).toBeGreaterThan(4));
    await act(async () => held.resolve(Response.json({ error: { code: "forbidden", message: "Current denied" } }, { status: 403 })));
    await view.findAllByText("You don't have access to this area."); absent(view);
  }
});

it.each(["builtin", "proxy"])("keeps %s same-session rows and drafts through ordinary session refresh", async (mode) => {
  const f = fixture({ ...a, auth_mode: mode }); const view = mount(f.client);
  for (const suffix of mode === "proxy" ? ["token", "role", "audit"] : ["token", "role", "audit", "user"]) await view.findByText(new RegExp(`A-only-${suffix}`));
  const label = view.getByPlaceholderText("label"); fireEvent.change(label, { target: { value: "Keep refresh draft" } });
  const count = f.reads.length;
  f.setSession(async () => Response.json({ ...a, auth_mode: mode, csrf_token: mode === "proxy" ? "rotated" : a.csrf_token }));
  await act(async () => { await f.client.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  expect(view.getByText(/A-only-token/)).toBeTruthy(); expect(f.reads).toHaveLength(count);
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep refresh draft");
});

it.each(["logout failure", "session verification failure"])("keeps retired rows unavailable after %s until a verified fresh read", async (failure) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  if (failure === "logout failure") {
    f.setLogout(async () => { throw new TypeError("uncertain cookie change"); });
    fireEvent.click(view.getByRole("button", { name: "Sign out" }));
    await view.findByText(/Sign-out could not be confirmed/);
  } else {
    f.setSession(async () => { throw new TypeError("offline"); });
    await act(async () => { await f.client.refetchQueries({ queryKey: sessionQuery.queryKey }); });
    await view.findByText(/cached session could not be verified/);
  }
  absent(view);
  const count = f.reads.length;
  await act(async () => { await f.client.refetchQueries({ queryKey: ["admin"] }); });
  expect(f.reads).toHaveLength(count); absent(view);
  f.setSession(async () => Response.json(a));
  f.setRead(async (name) => Response.json(rows("Recovered")[name]));
  await act(async () => { await f.client.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  await visible(view, "Recovered"); absent(view);
});

it("does not revive retired rows after accepted login with failed verification or uncertain login", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  await view.findByRole("form", { name: "Sign in" });
  f.setLogin(async () => { throw new TypeError("lost login response"); });
  fireEvent.change(view.getByLabelText("Username"), { target: { value: "B" } });
  fireEvent.change(view.getByLabelText("Password"), { target: { value: "password" } });
  fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
  await view.findByText(/Sign-in could not be confirmed/); absent(view);
  f.setLogin(async () => { f.setCurrent(b); return Response.json({}); });
  f.setSession(async () => { throw new TypeError("lost session response"); });
  fireEvent.change(view.getByLabelText("Password"), { target: { value: "password" } });
  fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
  await view.findByText(/Sign-in was accepted, but your signed-in session could not be confirmed/); absent(view);
  expect(view.getByLabelText("Password")).toHaveProperty("value", "");
  expect(view.getByLabelText("Username")).toHaveProperty("value", "B");
  const held = deferred<Response>(); f.setRead(() => held.promise);
  f.setSession(async () => Response.json(b));
  fireEvent.click(view.getAllByRole("button", { name: "Retry session" })[0]!);
  await waitFor(() => expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(b));
  await view.findByText("Signed in."); absent(view);
  await act(async () => held.resolve(Response.json({ error: { code: "forbidden", message: "B denied" } }, { status: 403 })));
  await view.findAllByText("You don't have access to this area."); absent(view);
});

it("hides cached rows when a same-lifetime refetch is denied", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  f.setRead(async () => Response.json({ error: { code: "forbidden", message: "Access removed" } }, { status: 403 }));
  await act(async () => { await f.client.refetchQueries({ queryKey: ["admin"] }); });
  await view.findAllByText("You don't have access to this area."); absent(view);
});

it("cleans subscriptions on repeated mounts and isolates independently created QueryClients", async () => {
  const f = fixture();
  const cache = f.client.getQueryCache(); const subscribe = cache.subscribe.bind(cache);
  let active = 0;
  vi.spyOn(cache, "subscribe").mockImplementation((listener) => {
    active++; const unsubscribe = subscribe(listener);
    return () => { active--; unsubscribe(); };
  });
  for (let count = 0; count < 3; count++) {
    const view = mount(f.client); await visible(view, "A"); view.unmount();
    expect(active).toBe(0);
  }
  const first = mount(f.client); await visible(first, "A");
  const secondClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  secondClient.setQueryData(sessionQuery.queryKey, a); secondClient.setQueryData(treeQuery.queryKey, tree);
  const second = mount(secondClient); await visible(second, "A");
  await act(async () => { f.client.setQueryData(sessionQuery.queryKey, out); });
  absent(first); await visible(second, "A");
  expect(secondClient.getQueryCache().findAll({ queryKey: ["admin"] }).filter((query) => query.state.data)).toHaveLength(4);
});

it("shows the specific local refusal for an admin action during pending AuthControls logout without sending a mutation", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const held = deferred<Response>(); f.setLogout(() => held.promise);
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  let text: string | null = null;
  try {
    await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([url]) => String(url).endsWith("/logout"))).toBe(true));
    absent(view);
    fireEvent.click(view.getByRole("button", { name: "Grant" }));
    await waitFor(() => expect(view.container.querySelector("[data-pb-admin-roles] .text-broken")).not.toBeNull());
    text = view.container.querySelector("[data-pb-admin-roles] .text-broken")!.textContent;
  } finally {
    await act(async () => { f.setCurrent(out); held.resolve(new Response(null, { status: 204 })); });
    await waitFor(() => expect(view.getByRole("button", { name: "Sign in" })).toHaveProperty("disabled", false));
  }
  expect(text).toContain("Sign-in state changed or is being updated. Check the action's outcome before trying again.");
  expect(f.mutations).toHaveLength(0);
});

it.each(["Mint", "Grant"])("initial session503 refuses %s while retiring populated rows and visible plaintext", async (action) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const original = vi.mocked(fetch).getMockImplementation()!;
  let posts = 0;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).includes("/admin/") && init?.method === "POST") {
      posts++; return Response.json({ plaintext: "initial-observation-secret" }, { status: 201 });
    }
    return original(input, init);
  });
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await view.findByText(/initial-observation-secret/);
  await waitFor(() => expect(f.client.isFetching({ queryKey: ["admin"] })).toBe(0));
  const label = view.getByPlaceholderText("label"); const subject = view.getByPlaceholderText("subject");
  fireEvent.change(label, { target: { value: "Keep mint draft" } });
  fireEvent.change(subject, { target: { value: "Keep grant draft" } });
  clearCsrfToken(); let observations = 0;
  f.setSession(async () => { observations++; return new Response(null, { status: 503 }); });
  const before = posts;
  fireEvent.click(view.getByRole("button", { name: action }));
  await view.findByText("Could not verify sign-in state. Check the action's outcome before trying again.");
  expect(posts).toBe(before); expect(observations).toBe(1); absent(view);
  expect(view.queryByText(/initial-observation-secret/)).toBeNull();
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep mint draft");
  expect(view.getByPlaceholderText("subject")).toBe(subject); expect(subject).toHaveProperty("value", "Keep grant draft");
  expect(view.getByRole("button", { name: "Retry session" })).toBeTruthy();
});

it("refuses the Admin action before sending or forced retry after missing original session metadata", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  let observations = 0; let writes = 0;
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/session")) return ++observations === 1 ? new Response(null, { status: 503 }) : Response.json(a);
    if (String(input).endsWith("/admin/roles") && init?.method === "POST") {
      writes++; return Response.json({ error: { code: "csrf_failed", message: "stale" } }, { status: 403 });
    }
    return original(input, init);
  });
  fireEvent.click(view.getByRole("button", { name: "Grant" }));
  await view.findByText("Could not verify sign-in state. Check the action's outcome before trying again.");
  expect(observations).toBe(1); expect(writes).toBe(0);
});


it.each((["other user", "new builtin token"] as const).flatMap((change) =>
  (["before commit", "after render"] as const).map((boundary) => [change, boundary] as const)))(
  "refuses a retained Grant after %s %s and permits an explicit fresh intent", async (change, boundary) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const subject = view.getByPlaceholderText("subject"); const issuer = view.getByPlaceholderText("issuer");
  const role = view.container.querySelector("[data-pb-role-value]")!;
  fireEvent.change(subject, { target: { value: "A retained intent" } });
  fireEvent.change(issuer, { target: { value: "A issuer" } }); fireEvent.change(role, { target: { value: "admin" } });
  const old = tokenAction(view.getByRole("button", { name: "Grant" }));
  const next = change === "other user" ? b : { ...a, csrf_token: "replacement-A-token" };
  const posts: { body: unknown; token: string | undefined }[] = [];
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/roles") && init?.method === "POST") {
      posts.push({ body: JSON.parse(String(init.body)), token: (init.headers as Record<string, string>)["X-CSRF-Token"] });
      return new Response(null, { status: 204 });
    }
    return original(input, init);
  });
  f.setCurrent(next); f.setSession(async () => Response.json(next));
  if (boundary === "before commit") await act(async () => { f.client.setQueryData(sessionQuery.queryKey, next); await old(); });
  else { await act(async () => { f.client.setQueryData(sessionQuery.queryKey, next); }); await view.findByRole("button", { name: "Retry session" }); }
  const reads = f.reads.length;
  if (boundary === "after render") await act(async () => { await old(); });
  expect(posts).toEqual([]); expect(f.reads).toHaveLength(reads);
  expect(view.getByPlaceholderText("subject")).toBe(subject); expect(subject).toHaveProperty("value", "A retained intent");
  expect(issuer).toHaveProperty("value", "A issuer"); expect(role).toHaveProperty("value", "admin");
  await view.findByText("Sign-in state changed or is being updated. Check the action's outcome before trying again.");
  fireEvent.click(view.getByRole("button", { name: "Retry session" }));
  await visible(view, next.username!);
  fireEvent.change(subject, { target: { value: "Fresh intent" } });
  fireEvent.click(view.getByRole("button", { name: "Grant" }));
  await waitFor(() => expect(posts).toEqual([{ body: { issuer: "A issuer", external_id: "Fresh intent", role: "admin" }, token: next.csrf_token! }]));
  await waitFor(() => expect(subject).toHaveProperty("value", ""));
});

it("refuses a retained same-account Grant after an owned generation change and verified recovery", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const subject = view.getByPlaceholderText("subject"); fireEvent.change(subject, { target: { value: "Old generation" } });
  const old = tokenAction(view.getByRole("button", { name: "Grant" }));
  const owned = beginAuthTransition("logout");
  try { await act(async () => { await Promise.resolve(); }); }
  finally { endAuthTransition(owned); }
  fireEvent.click(await view.findByRole("button", { name: "Retry session" })); await visible(view, "A");
  expect(view.queryByRole("button", { name: "Retry session" })).toBeNull();
  const reads = f.reads.length;
  await act(async () => { await old(); });
  expect(f.mutations).toEqual([]); expect(f.reads).toHaveLength(reads); expect(subject).toHaveProperty("value", "Old generation");
  await view.findByText("Sign-in state changed or is being updated. Check the action's outcome before trying again.");
  fireEvent.click(view.getByRole("button", { name: "Grant" }));
  await waitFor(() => expect(f.mutations).toHaveLength(1));
});

it.each(["before commit", "after observed POST"])("keeps the first Grant intent and edited draft on duplicate %s", async (boundary) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const held = deferred<Response>(); const posts: unknown[] = [];
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/roles") && init?.method === "POST") { posts.push(JSON.parse(String(init.body))); return held.promise; }
    if (String(input).endsWith("/admin/tokens") && init?.method === "POST") return Response.json({ plaintext: "independent-token" }, { status: 201 });
    return original(input, init);
  });
  const subject = view.getByPlaceholderText("subject"); const issuer = view.getByPlaceholderText("issuer");
  fireEvent.change(subject, { target: { value: "First submitted" } });
  const first = tokenAction(view.getByRole("button", { name: "Grant" }));
  fireEvent.change(subject, { target: { value: "Second draft" } });
  const second = tokenAction(view.getByRole("button", { name: "Grant" }));
  let done!: Promise<void>; let duplicate: Promise<void> | undefined;
  act(() => { done = first(); if (boundary === "before commit") duplicate = second(); });
  try {
    await waitFor(() => expect(posts.length).toBeGreaterThan(0));
    if (boundary === "after observed POST") await act(async () => { duplicate = second(); await new Promise((done) => setTimeout(done, 0)); });
    expect(posts).toEqual([{ issuer: "proxy", external_id: "First submitted", role: "viewer" }]);
    expect(view.getByRole("button", { name: "Grant" })).toHaveProperty("disabled", true);
    expect(subject).toHaveProperty("disabled", false);
    fireEvent.change(subject, { target: { value: "Newer draft" } }); fireEvent.change(issuer, { target: { value: "Newer issuer" } });
    fireEvent.change(view.container.querySelector("[data-pb-role-value]")!, { target: { value: "editor" } });
    fireEvent.click(view.getByRole("button", { name: "Mint" })); await view.findByText(/independent-token/);
  } finally { await act(async () => { held.resolve(new Response(null, { status: 204 })); await Promise.all([done, duplicate]); }); }
  expect(posts).toHaveLength(1); expect(view.getByPlaceholderText("subject")).toBe(subject); expect(subject).toHaveProperty("value", "Newer draft");
  expect(issuer).toHaveProperty("value", "Newer issuer"); expect(view.container.querySelector("[data-pb-role-value]")).toHaveProperty("value", "editor");
  expect(view.getByRole("button", { name: "Grant" })).toHaveProperty("disabled", false);
});

it.each(["network", "server"])("releases Grant after %s failure for explicit retry", async (failure) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A"); let posts = 0;
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/roles") && init?.method === "POST" && ++posts === 1) {
      if (failure === "network") throw new TypeError("lost response");
      return Response.json({ error: { code: "unavailable", message: "Grant unavailable" } }, { status: 503 });
    }
    return original(input, init);
  });
  const subject = view.getByPlaceholderText("subject"); fireEvent.change(subject, { target: { value: "Retry subject" } });
  fireEvent.click(view.getByRole("button", { name: "Grant" })); await view.findByText(failure === "network" ? "Request failed." : "Grant unavailable");
  expect(subject).toHaveProperty("value", "Retry subject"); expect(view.getByRole("button", { name: "Grant" })).toHaveProperty("disabled", false);
  fireEvent.click(view.getByRole("button", { name: "Grant" })); await waitFor(() => expect(subject).toHaveProperty("value", "")); expect(posts).toBe(2);
});

it.each([false, true])("holds Grant through refetch and releases after completion (failed: %s)", async (failed) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const held = deferred<Response>(); let refreshing = false;
  f.setRead(async (name) => { if (name === "roles") { refreshing = true; return held.promise; } return Response.json(rows("A")[name]); });
  const grant = tokenAction(view.getByRole("button", { name: "Grant" })); let done!: Promise<void>; let duplicate: Promise<void> | undefined;
  act(() => { done = grant(); });
  try {
    await waitFor(() => expect(refreshing).toBe(true));
    await act(async () => { duplicate = grant(); await new Promise((done) => setTimeout(done, 0)); });
    expect(f.mutations).toHaveLength(1); expect(view.getByRole("button", { name: "Grant" })).toHaveProperty("disabled", true);
  } finally { await act(async () => { held.resolve(failed ? Response.json({ error: { code: "unavailable", message: "Role list unavailable" } }, { status: 503 }) : Response.json(rows("A").roles)); await Promise.all([done, duplicate]); }); }
  expect(view.getByRole("button", { name: "Grant" })).toHaveProperty("disabled", false);
  f.setRead(async (name) => Response.json(rows("A")[name]));
  fireEvent.click(view.getByRole("button", { name: "Grant" })); await waitFor(() => expect(f.mutations).toHaveLength(2));
});

it.each(["builtin", "proxy"])("keeps a pending Grant lease after same-identity %s verification", async (mode) => {
  const f = fixture({ ...a, auth_mode: mode }); const view = mount(f.client); await within(view.container).findByText(/A-only-role/);
  const held = deferred<Response>(); const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => String(input).endsWith("/admin/roles") && init?.method === "POST" ?
    (f.mutations.push(String(input)), held.promise) : original(input, init));
  const grant = tokenAction(view.getByRole("button", { name: "Grant" })); let done!: Promise<void>; let duplicate: Promise<void> | undefined;
  act(() => { done = grant(); });
  try {
    await waitFor(() => expect(f.mutations).toHaveLength(1));
    f.setSession(async () => Response.json({ ...a, auth_mode: mode, csrf_token: mode === "proxy" ? "proxy-rotation" : a.csrf_token }));
    await act(async () => { await csrfToken(true); await f.client.refetchQueries({ queryKey: sessionQuery.queryKey }); duplicate = grant(); await new Promise((done) => setTimeout(done, 0)); });
    expect(f.mutations).toHaveLength(1); expect(view.getByRole("button", { name: "Grant" })).toHaveProperty("disabled", true);
  } finally { await act(async () => { held.resolve(new Response(null, { status: 204 })); await Promise.all([done, duplicate]); }); }
});

it.each(["success", "server failure", "local refusal"])("lets B acquire Grant while A is held and fences A's late %s and release", async (outcome) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const heldA = deferred<Response>(); const heldB = deferred<Response>(); let posts = 0;
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/roles") && init?.method === "POST") return ++posts === 1 ? heldA.promise : heldB.promise;
    return original(input, init);
  });
  const subject = view.getByPlaceholderText("subject"); fireEvent.change(subject, { target: { value: "A intent" } });
  const old = tokenAction(view.getByRole("button", { name: "Grant" })); let doneA!: Promise<void>; let doneB: Promise<void> | undefined; let stale: Promise<void> | undefined; let duplicate: Promise<void> | undefined;
  act(() => { doneA = old(); });
  try {
    await waitFor(() => expect(posts).toBe(1));
    f.setCurrent(b); f.setSession(async () => Response.json(b));
    await act(async () => { clearCsrfToken(); f.client.setQueryData(sessionQuery.queryKey, b); });
    fireEvent.click(view.getByRole("button", { name: "Retry session" })); await visible(view, "B");
    fireEvent.change(subject, { target: { value: "B intent" } }); const fresh = tokenAction(view.getByRole("button", { name: "Grant" }));
    act(() => { doneB = fresh(); }); await waitFor(() => expect(posts).toBe(2));
    const reads = f.reads.length;
    await act(async () => {
      heldA.resolve(outcome === "success" ? new Response(null, { status: 204 }) : Response.json({ error: { code: outcome === "local refusal" ? "csrf_failed" : "unavailable", message: "Retired A failure" } }, { status: outcome === "local refusal" ? 403 : 503 }));
      await doneA; stale = old(); duplicate = fresh(); await new Promise((done) => setTimeout(done, 0));
    });
    expect(posts).toBe(2); expect(f.reads).toHaveLength(reads); expect(subject).toHaveProperty("value", "B intent");
    expect(view.queryByText(/Retired A failure|Sign-in state changed/)).toBeNull(); expect(view.getByRole("button", { name: "Grant" })).toHaveProperty("disabled", true);
  } finally { await act(async () => { heldA.resolve(new Response(null, { status: 204 })); heldB.resolve(new Response(null, { status: 204 })); await Promise.all([doneA, doneB, stale, duplicate]); }); }
  expect(subject).toHaveProperty("value", ""); expect(view.getByRole("button", { name: "Grant" })).toHaveProperty("disabled", false);
  // A retained old callback cannot replace a newer ordinary refusal notice.
  f.setSession(async () => Response.json(b));
  vi.mocked(fetch).mockImplementation(async (input, init) => String(input).endsWith("/admin/roles") && init?.method === "POST" ?
    Response.json({ error: { code: "unavailable", message: "Current B notice" } }, { status: 503 }) : original(input, init));
  fireEvent.click(view.getByRole("button", { name: "Grant" })); await view.findByText("Current B notice");
  await act(async () => { await old(); }); expect(view.getByText("Current B notice")).toBeTruthy();
});

it("fences held and retained Grant callbacks after unmount", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const held = deferred<Response>(); const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => String(input).endsWith("/admin/roles") && init?.method === "POST" ?
    (f.mutations.push(String(input)), held.promise) : original(input, init));
  const old = tokenAction(view.getByRole("button", { name: "Grant" })); let done!: Promise<void>;
  act(() => { done = old(); }); let reads = f.reads.length;
  try { await waitFor(() => expect(f.mutations).toHaveLength(1)); reads = f.reads.length; view.unmount(); }
  finally { await act(async () => { held.resolve(new Response(null, { status: 204 })); await done; await old(); }); }
  expect(f.mutations).toHaveLength(1); expect(f.reads).toHaveLength(reads);
});


it("retains a subject edited during the only accepted Grant while preserving the form nodes", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const held = deferred<Response>(); const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => String(input).endsWith("/admin/roles") && init?.method === "POST" ?
    (f.mutations.push(String(input)), held.promise) : original(input, init));
  const subject = view.getByPlaceholderText("subject"); fireEvent.change(subject, { target: { value: "Submitted subject" } });
  const grant = tokenAction(view.getByRole("button", { name: "Grant" })); let done!: Promise<void>;
  act(() => { done = grant(); });
  try {
    await waitFor(() => expect(f.mutations).toHaveLength(1));
    fireEvent.change(subject, { target: { value: "Next subject" } });
  } finally { await act(async () => { held.resolve(new Response(null, { status: 204 })); await done; }); }
  expect(view.getByPlaceholderText("subject")).toBe(subject); expect(subject).toHaveProperty("value", "Next subject");
});

function ExplicitVerificationDefenseControl() {
  const { lifetime, ready } = useAdminReadLifetime();
  return <button type="button" onClick={() => lifetime.prepareVerification()}>Prepare verification defense control ({String(ready)})</button>;
}

it.each(["success", "csrf_failed"])("fences an old mint %s across explicit method-level preparation and same-identity verification", async (outcome) => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const control = render(<QueryClientProvider client={f.client}><ExplicitVerificationDefenseControl /></QueryClientProvider>);
  const held = deferred<Response>(); let posts = 0;
  let sessions = 0; f.setSession(async () => { sessions++; return Response.json(a); });
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/tokens") && init?.method === "POST") { posts++; return held.promise; }
    return original(input, init);
  });
  const label = view.getByPlaceholderText("label"); fireEvent.change(label, { target: { value: "Keep explicit verification label" } });
  let done!: Promise<void>; act(() => { done = tokenAction(view.getByRole("button", { name: "Mint" }))(); });
  try {
    await waitFor(() => expect(posts).toBe(1));
    fireEvent.click(within(control.container).getByRole("button"));
    absent(view);
    await act(async () => { await f.client.fetchQuery({ ...sessionQuery, staleTime: 0 }); });
    await visible(view, "A");
    const reads = f.reads.length;
    const verifiedSessions = sessions;
    await act(async () => {
      held.resolve(outcome === "success" ? Response.json({ plaintext: "explicitly-retired-secret" }, { status: 201 }) :
        Response.json({ error: { code: "csrf_failed", message: "old csrf failure" } }, { status: 403 }));
      await done;
    });
    expect(posts).toBe(1); expect(f.reads).toHaveLength(reads);
    expect(sessions).toBe(verifiedSessions + (outcome === "csrf_failed" ? 1 : 0));
    expect(view.queryByText(/explicitly-retired-secret|old csrf failure|Sign-in state changed/)).toBeNull();
    expect(view.container.querySelector("[data-pb-minted-token]")).toBeNull();
    expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep explicit verification label");
  } finally {
    await act(async () => { held.resolve(Response.json({ plaintext: "explicitly-retired-secret" }, { status: 201 })); await done; });
    control.unmount(); view.unmount(); f.client.clear();
  }
});

it("clears displayed plaintext immediately at explicit method-level preparation while preserving its label draft", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const control = render(<QueryClientProvider client={f.client}><ExplicitVerificationDefenseControl /></QueryClientProvider>);
  let posts = 0; const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/tokens") && init?.method === "POST") { posts++; return Response.json({ plaintext: "displayed-before-preparation" }, { status: 201 }); }
    return original(input, init);
  });
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await view.findByText(/displayed-before-preparation/);
  await waitFor(() => expect(view.getByRole("button", { name: "Mint" })).toHaveProperty("disabled", false));
  const label = view.getByPlaceholderText("label"); fireEvent.change(label, { target: { value: "Keep displayed-secret label" } });
  fireEvent.click(within(control.container).getByRole("button"));
  expect(view.container.querySelector("[data-pb-minted-token]")).toBeNull(); absent(view);
  expect(within(control.container).getByRole("button").textContent).toContain("false");
  await act(async () => { await f.client.fetchQuery({ ...sessionQuery, staleTime: 0 }); });
  await visible(view, "A");
  expect(view.queryByText(/displayed-before-preparation/)).toBeNull(); expect(posts).toBe(1);
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep displayed-secret label");
  control.unmount(); view.unmount(); f.client.clear();
});

it("keeps the same-client login owner's Admin hold while a second Account explicitly verifies", async () => {
  const f = fixture(out); const view = mount(f.client);
  const second = render(<QueryClientProvider client={f.client}><AuthControls /><ExplicitVerificationDefenseControl /></QueryClientProvider>);
  const one = within(view.container); const two = within(second.container);
  const label = await one.findByPlaceholderText("label"); fireEvent.change(label, { target: { value: "Keep shared-owner draft" } });
  const held = deferred<Response>(); let started = false; let settled = false; let sessions = 0;
  f.setLogin(async () => { started = true; f.setCurrent(b); const response = await held.promise; settled = true; return response; });
  f.setSession(async () => { sessions++; return Response.json(b); });
  try {
    fireEvent.change(await one.findByLabelText("Username"), { target: { value: "B" } });
    fireEvent.change(one.getByLabelText("Password"), { target: { value: "password" } });
    fireEvent.submit(one.getByRole("form", { name: "Sign in" }));
    await waitFor(() => expect(started).toBe(true));
    await two.findByText(/Your cached session could not be verified/);
    fireEvent.click(two.getByRole("button", { name: "Retry session" }));
    await waitFor(() => expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(b));
    await waitFor(() => expect(f.client.isFetching({ queryKey: sessionQuery.queryKey })).toBe(0));
    expect(sessions).toBe(1); expect(settled).toBe(false); expect(f.reads).toHaveLength(0);
    expect(two.getByRole("button", { name: /Prepare verification defense/ }).textContent).toContain("false");
    fireEvent.click(one.getByRole("button", { name: "Mint" }));
    await one.findByText("Sign-in state changed or is being updated. Check the action's outcome before trying again.");
    await expect(withCsrf(async () => { throw new Error("must not send during owned login"); })).rejects.toBeInstanceOf(MutationSessionChangedError);
    expect(f.mutations).toEqual([]); absent(view, "B");
    expect(one.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep shared-owner draft");
  } finally {
    await act(async () => held.resolve(Response.json({})));
    await one.findByText("Signed in. Your open drafts are still here.");
    await visible(view, "B");
    second.unmount(); view.unmount(); f.client.clear();
  }
  expect(settled).toBe(true); expect(sessions).toBe(2);
});

it("rejects a held explicit verification body superseded by independent CSRF evidence and permits fresh recovery", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  const label = view.getByPlaceholderText("label"); fireEvent.change(label, { target: { value: "Keep superseded explicit draft" } });
  f.setSession(async () => new Response(null, { status: 503 }));
  await act(async () => { await csrfToken(true); });
  const held = heldSession("body", a); f.setSession(held.read);
  try {
    fireEvent.click(view.getByRole("button", { name: "Retry session" }));
    await held.started;
    f.setSession(async () => Response.json(b));
    await act(async () => { await csrfToken(true); });
    absent(view); absent(view, "B");
  } finally {
    await act(async () => held.release());
  }
  await view.findByRole("button", { name: "Retry session" });
  expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(a); absent(view); absent(view, "B");
  f.setRead(async (name) => Response.json(rows("B")[name]));
  fireEvent.click(view.getByRole("button", { name: "Retry session" }));
  await visible(view, "B"); absent(view);
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep superseded explicit draft");
});

it.each(["builtin", "proxy"] as const)("verified anonymous %s Admin explains access without enabling authority", async (auth_mode) => {
  const f = fixture({ ...out, auth_mode }); const view = mount(f.client);
  try {
    await view.findAllByText(auth_mode === "builtin" ? "Sign in to view administration." : "Use your server's external sign-in method to view administration.");
    expect(f.reads).toEqual([]); expect(f.mutations).toEqual([]);
    for (const action of ["Mint", "Grant"]) fireEvent.click(view.getByRole("button", { name: action }));
    expect(f.mutations).toEqual([]); expect(f.reads).toEqual([]);
    const draft = view.getByPlaceholderText("label"); fireEvent.change(draft, { target: { value: "Keep anonymous draft" } });
    if (auth_mode === "builtin") await login(view);
    else {
      f.setCurrent({ ...b, auth_mode });
      fireEvent.click(view.getByRole("button", { name: "Retry session" }));
      for (const suffix of ["token", "role", "audit"]) await view.findByText(new RegExp(`B-only-${suffix}`));
      expect(view.container.querySelector("[data-pb-admin-users]")).toBeNull();
    }
    expect(f.reads.length).toBeGreaterThan(0); expect(f.mutations).toEqual([]);
    expect(view.getByPlaceholderText("label")).toBe(draft); expect(draft).toHaveProperty("value", "Keep anonymous draft");
  } finally { view.unmount(); f.client.clear(); }
});

it("cached anonymity during held and failed verification remains waiting and unprivileged", async () => {
  const f = fixture(out); const held = deferred<Response>(); const view = mount(f.client);
  let authority!: ReturnType<typeof useAdminReadLifetime>;
  function Probe() { authority = useAdminReadLifetime(); return null; }
  const probe = render(<QueryClientProvider client={f.client}><Probe /></QueryClientProvider>);
  try {
    await view.findAllByText("Sign in to view administration.");
    const epoch = authority.epoch; expect(authority.anonymous).toBe(true);
    f.setSession(async () => held.promise);
    const verification = f.client.fetchQuery({ ...sessionQuery, staleTime: 0 });
    await waitFor(() => expect(f.client.isFetching({ queryKey: sessionQuery.queryKey })).toBe(1));
    expect(view.queryAllByText("Sign in to view administration.")).toHaveLength(0);
    expect(authority.epoch).toBe(epoch); expect(authority.ready).toBe(false); expect(authority.anonymous).toBe(false);
    expect(view.container.querySelector("[data-pb-admin-read-loading]")).toBeTruthy();
    await act(async () => { held.resolve(new Response(null, { status: 503 })); await verification.catch(() => {}); });
    expect(view.queryAllByText("Sign in to view administration.")).toHaveLength(0); expect(f.reads).toEqual([]); expect(f.mutations).toEqual([]);
    expect(authority.uncertain).toBe(true); expect(authority.ready).toBe(false);
  } finally { held.resolve(Response.json(out)); probe.unmount(); view.unmount(); f.client.clear(); }
});

it("session fetch notification does not adopt stale cached A after transport B", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  let authority!: ReturnType<typeof useAdminReadLifetime>;
  function Probe() { authority = useAdminReadLifetime(); return null; }
  const probe = render(<QueryClientProvider client={f.client}><Probe /></QueryClientProvider>);
  const held = deferred<Response>(); const started = deferred<void>(); let verification: Promise<unknown> | undefined;
  try {
    f.setCurrent(b); f.setSession(async () => Response.json(b)); await act(async () => { await csrfToken(true); });
    const epoch = authority.epoch; expect(authority.ready).toBe(false); expect(f.client.getQueryData(sessionQuery.queryKey)).toEqual(a);
    f.setSession(async () => { started.resolve(); return held.promise; });
    await act(async () => { verification = f.client.fetchQuery({ ...sessionQuery, staleTime: 0 }); await started.promise; });
    expect(authority.epoch).toBe(epoch); expect(authority.ready).toBe(false);
    await act(async () => { observeTransportSession(b); });
    expect(authority.epoch).toBe(epoch);
    await act(async () => { held.resolve(Response.json(b)); await verification; });
    await visible(view, "B"); expect(authority.ready).toBe(true); absent(view);
  } finally { await act(async () => { held.resolve(Response.json(b)); await verification?.catch(() => {}); }); probe.unmount(); view.unmount(); f.client.clear(); }
});

it("keeps unticketed authenticated cache replacement retired until a post-retirement verification succeeds", async () => {
  const f = fixture(); const view = mount(f.client); await visible(view, "A");
  let authority!: ReturnType<typeof useAdminReadLifetime>;
  function Probe() { authority = useAdminReadLifetime(); return null; }
  const probe = render(<QueryClientProvider client={f.client}><Probe /></QueryClientProvider>);
  const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/admin/tokens") && init?.method === "POST") {
      f.mutations.push(String(input));
      return Response.json({ plaintext: "retired-cache-owner-secret" }, { status: 201 });
    }
    return original(input, init);
  });
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await view.findByText(/retired-cache-owner-secret/);
  await waitFor(() => expect(view.getByRole("button", { name: "Mint" })).toHaveProperty("disabled", false));
  const label = view.getByPlaceholderText("label"); const subject = view.getByPlaceholderText("subject");
  fireEvent.change(label, { target: { value: "Keep cache replacement label" } });
  fireEvent.change(subject, { target: { value: "Keep cache replacement subject" } });
  const revoke = tokenAction(view.getByRole("button", { name: "Revoke" }));
  const oldRead = heldSession("body", b); const verification = heldSession("body", b);
  f.setSession(oldRead.read);
  const old = readSessionForClient(f.client, new AbortController().signal).catch((error: unknown) => error);
  try {
    await oldRead.started;
    const epoch = authority.epoch; const reads = f.reads.length;
    f.setCurrent(b); f.setRead(async (name) => Response.json(rows("B")[name])); f.setSession(verification.read);
    await act(async () => { f.client.setQueryData(sessionQuery.queryKey, b); });
    expect(authority.epoch).toBeGreaterThan(epoch);
    expect(authority.ready).toBe(false); expect(authority.uncertain).toBe(true);
    absent(view); absent(view, "B");
    expect(view.queryByText(/retired-cache-owner-secret/)).toBeNull();
    expect(f.reads).toHaveLength(reads);
    // Invoke current Mint/Grant handlers as well as the retained rendered Revoke handler.
    await act(async () => {
      await tokenAction(view.getByRole("button", { name: "Mint" }))();
      await revoke();
      await tokenAction(view.getByRole("button", { name: "Grant" }))();
    });
    expect(f.mutations).toHaveLength(1); expect(f.reads).toHaveLength(reads);
    await act(async () => { oldRead.release(); expect(await old).toBeInstanceOf(CancelledError); });
    expect(authority.ready).toBe(false); absent(view, "B");
    fireEvent.click(view.getByRole("button", { name: "Retry session" }));
    await verification.started;
    expect(authority.ready).toBe(false); expect(f.reads).toHaveLength(reads);
    await act(async () => { verification.release(); });
    await visible(view, "B"); absent(view);
    expect(authority.ready).toBe(true); expect(authority.uncertain).toBe(false);
    expect(view.queryByText(/retired-cache-owner-secret/)).toBeNull(); expect(f.mutations).toHaveLength(1);
    expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep cache replacement label");
    expect(view.getByPlaceholderText("subject")).toBe(subject); expect(subject).toHaveProperty("value", "Keep cache replacement subject");
  } finally {
    await act(async () => { oldRead.release(); verification.release(); await old; });
    probe.unmount(); view.unmount(); f.client.clear();
  }
});
