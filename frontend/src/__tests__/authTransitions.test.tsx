import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { act, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ApiError } from "../api/client";
import { clearCsrfToken } from "../api/csrf";
import { pageByPathQuery, pageHtmlQuery, pageQuery, sessionQuery, treeQuery } from "../api/queries";
import { createAppRouter } from "../router";
import type { PageResponse, SessionResponse, TreeResponse } from "../api/types";

const out = { authenticated: false, username: null, csrf_token: null, auth_mode: "builtin" };
const inside = { authenticated: true, username: "reader", csrf_token: "current-token", auth_mode: "builtin" };
const note: PageResponse = { id: "note", root: "docs", path: "guides/index.md", slug: "index", url: "/docs/guides", title: "Guides", markdown: "Text", frontmatter: {}, content_hash: "hash", commit: null,
  id_materialized: true, citation: { page_id: "note", heading_id: null, path: "guides/index.md", content_hash: "hash", commit: null, uri: "plainbase://note" } };
const html = { ...note, html: "<p>Retained folder text.</p>", headings: [] };
const tree: TreeResponse = { roots: [{ root: "docs", primary: true, available: true, editable: true, tree: { type: "folder", name: "", title: null, description: null, page_count: 1, path: "", url: "/docs", children: [
  { type: "folder", name: "guides", title: "Guides", description: null, page_count: 1, path: "guides", url: "/docs/guides", children: [
    { type: "page", id: "note", path: "guides/index.md", slug: "index", title: "Guides", url: "/docs/guides", status: "active", updated: null },
  ] },
] } }] };
const refused = () => Response.json({ error: { code: "unauthorized", message: "Old session refused" } }, { status: 401 });
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>((done) => { resolve = done; }); return { promise, resolve }; }
function mount(client: QueryClient, path: string) {
  const router = createAppRouter(client, createMemoryHistory({ initialEntries: [path] }));
  return { ...render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>), router };
}
function client(authenticated = false) {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  const result = new QueryClient({ defaultOptions: { queries: { retry: false, retryOnMount: false, refetchOnWindowFocus: false } } });
  result.setQueryData(sessionQuery.queryKey, authenticated ? inside : out);
  result.setQueryData(treeQuery.queryKey, tree);
  return result;
}
async function login(view: ReturnType<typeof render>) {
  fireEvent.change(await view.findByLabelText("Username"), { target: { value: "reader" } });
  fireEvent.change(view.getByLabelText("Password"), { target: { value: "password" } });
  fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
}
afterEach(() => { vi.unstubAllGlobals(); clearCsrfToken(); notifyManager.setScheduler((callback) => setTimeout(callback, 0)); });

function privilegedMint() {
  let current: SessionResponse = inside;
  let denyReads = false; let failVerification = false;
  let mintRequests = 0; let tokenReads = 0; let adminReads = 0; let logoutStarted = false;
  const writes: string[] = [];
  const minted = deferred<Response>(); const logout = deferred<void>();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) {
      if (failVerification) throw new TypeError("lost session verification");
      return Response.json(current);
    }
    if (url.endsWith("/logout")) { logoutStarted = true; await logout.promise; throw new TypeError("lost logout response"); }
    if (url.includes("/admin/") && init?.method === "POST") {
      writes.push(url);
      if (url.endsWith("/admin/tokens")) mintRequests++;
      return minted.promise;
    }
    if (url.endsWith("/admin/tokens")) tokenReads++;
    if (url.includes("/admin/")) {
      adminReads++;
      if (denyReads) return Response.json({ error: { code: "forbidden", message: "Current admin reads denied" } }, { status: 403 });
      if (url.includes("/tokens")) return Response.json({ tokens: [{ id: "revoke-me", label: "Existing token", mode: "read-only" }] });
      if (url.includes("/roles")) return Response.json({ roles: [] });
      if (url.includes("/audit")) return Response.json({ entries: [] });
      if (url.includes("/users")) return Response.json({ users: [] });
    }
    return Response.json(tree);
  }));
  const qc = client(true); const view = mount(qc, "/admin");
  return { qc, view, minted, logout, writes, get logoutStarted() { return logoutStarted; }, get mintRequests() { return mintRequests; }, get adminReads() { return adminReads; },
    get tokenReads() { return tokenReads; }, deny: () => { denyReads = true; }, failVerification: () => { failVerification = true; },
    recover: () => { failVerification = false; }, replaceSession: () => { current = { ...inside, csrf_token: "replacement-builtin-session" }; qc.setQueryData(sessionQuery.queryKey, current); } };
}

async function retirePrivilegedMint(f: ReturnType<typeof privilegedMint>, retirement: string) {
  const { view } = f;
  f.deny();
  let visibleDuringLogout = false;
  if (retirement === "uncertain logout") {
    fireEvent.click(view.getByRole("button", { name: "Sign out" }));
    try {
      await waitFor(() => expect(f.logoutStarted).toBe(true));
      visibleDuringLogout = view.container.querySelector("[data-pb-minted-token]") !== null;
    } finally {
      await act(async () => f.logout.resolve());
      await waitFor(() => expect(view.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false));
    }
    await view.findByText(/Sign-out could not be confirmed/);
    expect(f.qc.getQueryData(sessionQuery.queryKey)).toEqual(inside);
  } else if (retirement === "builtin replacement") {
    const reads = f.adminReads;
    await act(async () => f.replaceSession());
    expect(view.container.querySelector("[data-pb-minted-token]")).toBeNull();
    expect(f.adminReads).toBe(reads);
    fireEvent.click(view.getByRole("button", { name: "Retry session" }));
    await view.findAllByText("You don't have access to this area.");
  } else {
    f.failVerification();
    await act(async () => { await f.qc.refetchQueries({ queryKey: sessionQuery.queryKey }); });
    await view.findByText(/cached session could not be verified/);
  }
  return visibleDuringLogout;
}

it.each(["uncertain logout", "builtin replacement", "verification failure"])("does not publish a held successful mint after %s retires admin authority", async (retirement) => {
  const f = privilegedMint(); const { view } = f;
  const label = await view.findByPlaceholderText("label");
  fireEvent.change(label, { target: { value: "Keep privileged draft" } });
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await waitFor(() => expect(f.mintRequests).toBe(1));
  await retirePrivilegedMint(f, retirement);
  const reads = f.tokenReads;
  await act(async () => f.minted.resolve(Response.json({ id: "retired", plaintext: "retired-privileged-secret" }, { status: 201 })));
  expect(view.queryByText(/retired-privileged-secret/)).toBeNull();
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep privileged draft");
  expect(f.mintRequests).toBe(1); expect(f.tokenReads).toBe(reads);
  f.recover();
  await act(async () => { await f.qc.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  expect(view.queryByText(/retired-privileged-secret/)).toBeNull();
  expect(label).toHaveProperty("value", "Keep privileged draft");
});

it.each([
  ["Grant", "uncertain logout"], ["Revoke", "uncertain logout"], ["Grant", "builtin replacement"], ["Revoke", "builtin replacement"],
])("suppresses a retired %s success and its refetch after %s", async (action, retirement) => {
  const f = privilegedMint(); const { view } = f;
  const subject = await view.findByPlaceholderText("subject");
  fireEvent.change(subject, { target: { value: "Keep grant subject" } });
  fireEvent.click(await view.findByRole("button", { name: action }));
  await waitFor(() => expect(f.writes).toHaveLength(1));
  expect(f.writes[0]).toBe(action === "Grant" ? "/api/v1/admin/roles" : "/api/v1/admin/tokens/revoke-me/revoke");
  await retirePrivilegedMint(f, retirement);
  const reads = f.adminReads;
  await act(async () => f.minted.resolve(new Response(null, { status: 204 })));
  expect(view.getByPlaceholderText("subject")).toBe(subject); expect(subject).toHaveProperty("value", "Keep grant subject");
  expect(f.adminReads).toBe(reads); expect(f.writes).toHaveLength(1);
});

it.each(["uncertain logout", "builtin replacement", "verification failure"])("clears displayed plaintext across %s while retaining the next label draft", async (retirement) => {
  const f = privilegedMint(); const { view } = f;
  const label = await view.findByPlaceholderText("label");
  fireEvent.change(label, { target: { value: "Minted label" } });
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await waitFor(() => expect(f.mintRequests).toBe(1));
  await act(async () => f.minted.resolve(Response.json({ id: "shown", plaintext: "displayed-privileged-secret" }, { status: 201 })));
  await view.findByText(/displayed-privileged-secret/);
  await waitFor(() => expect(f.qc.isFetching({ queryKey: ["admin"] })).toBe(0));
  fireEvent.change(label, { target: { value: "Keep next label draft" } });
  const visibleDuringLogout = await retirePrivilegedMint(f, retirement);
  if (retirement === "uncertain logout") expect(visibleDuringLogout).toBe(false);
  expect(view.queryByText(/displayed-privileged-secret/)).toBeNull();
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep next label draft");
  f.recover();
  await act(async () => { await f.qc.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  expect(view.queryByText(/displayed-privileged-secret/)).toBeNull();
  expect(label).toHaveProperty("value", "Keep next label draft"); expect(f.mintRequests).toBe(1);
});

it.each(["response", "body"])("does not resend A's grant as B after its delayed csrf_failed %s is released", async (delay) => {
  let current: SessionResponse = inside;
  let grants = 0; let bodyStarted = false;
  const response = deferred<Response>();
  const body = deferred<{ error: { code: string } }>();
  const failed = Response.json({ error: { code: "csrf_failed", message: "stale" } }, { status: 403 });
  if (delay === "body") vi.spyOn(failed, "clone").mockImplementation(() => ({ json: () => { bodyStarted = true; return body.promise; } }) as Response);
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(current);
    if (url.endsWith("/logout")) { current = out; return new Response(null, { status: 204 }); }
    if (url.endsWith("/login")) { current = { ...inside, username: "B", csrf_token: "B-token" }; return Response.json({}); }
    if (url.endsWith("/admin/roles") && init?.method === "POST") {
      grants++;
      return grants === 1 ? delay === "response" ? response.promise : failed : new Response(null, { status: 204 });
    }
    if (url.endsWith("/admin/roles")) return Response.json({ roles: [] });
    if (url.endsWith("/admin/tokens")) return Response.json({ tokens: [] });
    if (url.endsWith("/admin/audit")) return Response.json({ entries: [] });
    if (url.endsWith("/admin/users")) return Response.json({ users: [] });
    return Response.json(tree);
  }));
  const qc = client(true);
  const view = mount(qc, "/admin");
  const subject = await view.findByPlaceholderText("subject");
  fireEvent.change(subject, { target: { value: "Keep grant draft" } });
  fireEvent.click(view.getByRole("button", { name: "Grant" }));
  await waitFor(() => expect(grants).toBe(1));
  if (delay === "body") await waitFor(() => expect(bodyStarted).toBe(true));
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  await login(view);
  await waitFor(() => expect(qc.getQueryData(sessionQuery.queryKey)).toEqual({ ...inside, username: "B", csrf_token: "B-token" }));
  await view.findByText("Signed in.");
  await act(async () => {
    if (delay === "response") response.resolve(failed);
    else body.resolve({ error: { code: "csrf_failed" } });
    await new Promise((done) => setTimeout(done, 0));
  });
  expect(grants).toBe(1); // Assert the mutation transport, not only result suppression.
  expect(subject).toHaveProperty("value", "Keep grant draft");
});

it("keeps a nested folder discussion draft mounted while its intentional 404 is being retried after login", async () => {
  let authenticated = true;
  const pending = deferred<Response>(); let recovering = false;
  const qc = client(true);
  await qc.fetchQuery({ ...pageByPathQuery("docs/guides"), queryFn: async () => { throw new ApiError(404, "not_found", "Folder has no by-path page"); } }).catch(() => {});
  qc.setQueryData(pageQuery("note", "docs").queryKey, note);
  qc.setQueryData(pageHtmlQuery("note", "docs").queryKey, html);
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(authenticated ? inside : out);
    if (url.endsWith("/logout")) { authenticated = false; return new Response(null, { status: 204 }); }
    if (url.endsWith("/login")) { authenticated = true; return Response.json({}); }
    if (url.includes("/by-path/")) { recovering = true; return pending.promise; }
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    return Response.json(note);
  }));
  const view = mount(qc, "/docs/guides");
  fireEvent.click(await view.findByRole("button", { name: "Start a discussion" }));
  const composer = await view.findByRole("textbox", { name: "Comment" });
  fireEvent.change(composer, { target: { value: "Keep nested folder draft" } });
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  await login(view);
  await waitFor(() => expect(recovering).toBe(true));
  expect(view.getByRole("textbox", { name: "Comment" })).toBe(composer);
  await act(async () => pending.resolve(Response.json({ error: { code: "not_found", message: "Intentional folder 404" } }, { status: 404 })));
  expect(view.getByRole("textbox", { name: "Comment" })).toHaveProperty("value", "Keep nested folder draft");
});

it("restarts an in-flight anonymous read and ignores its late 401 without clearing successful cached reads", async () => {
  let authenticated = false; let requests = 0;
  const old = deferred<Response>();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(authenticated ? inside : out);
    if (url.endsWith("/login")) { authenticated = true; return Response.json({}); }
    if (url.includes("/by-path/")) { requests++; return requests === 1 ? old.promise : Response.json({ ...note, id: "ordinary", url: "/docs/note" }); }
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    if (url.includes("/html")) return Response.json({ ...html, id: "ordinary", url: "/docs/note" });
    return Response.json({ ...note, id: "ordinary", url: "/docs/note" });
  }));
  const qc = client(); const retained = { untouched: true }; qc.setQueryData(["successful-idle"], retained);
  const view = mount(qc, "/docs/note");
  await waitFor(() => expect(requests).toBe(1));
  await login(view);
  await waitFor(() => expect(requests).toBe(2));
  await view.findByText("Retained folder text.");
  await act(async () => old.resolve(refused()));
  expect(qc.getQueryState(pageByPathQuery("docs/note").queryKey)?.status).toBe("success");
  expect(qc.getQueryData(["successful-idle"])).toBe(retained);
});

it("warns when cached signed-in session data could not be reverified", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => { throw new TypeError("offline"); }));
  const qc = client(true); const view = mount(qc, "/docs");
  await view.findByRole("button", { name: "Sign out" });
  await act(async () => { await qc.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  expect(view.getByRole("alert").textContent).toContain("could not be verified");
  expect(view.getByRole("button", { name: "Retry session" })).toBeTruthy();
});

it("recovers Admin reads on login and prevents a late old-auth Admin response from replacing fresh rows", async () => {
  let authenticated = false; let tokenReads = 0;
  const old = deferred<Response>();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(authenticated ? inside : out);
    if (url.endsWith("/logout")) { authenticated = false; return new Response(null, { status: 204 }); }
    if (url.endsWith("/login")) { authenticated = true; return Response.json({}); }
    if (url.includes("/admin/tokens")) { tokenReads++; return tokenReads === 1 ? old.promise : Response.json({ tokens: [{ id: "fresh", label: "Current token", mode: "read-only" }] }); }
    if (url.includes("/admin/roles")) return authenticated ? Response.json({ roles: [] }) : refused();
    if (url.includes("/admin/audit")) return authenticated ? Response.json({ entries: [] }) : refused();
    if (url.includes("/admin/users")) return authenticated ? Response.json({ users: [{ id: "reader", username: "Current user" }] }) : refused();
    return Response.json(tree);
  }));
  const qc = client(); const view = mount(qc, "/admin");
  await view.findByPlaceholderText("label");
  expect(tokenReads).toBe(0); // Anonymous forms retain drafts without issuing privileged reads.
  await login(view);
  await waitFor(() => expect(tokenReads).toBe(1));
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  await login(view);
  await view.findByText("Current user");
  await view.findByText(/Current token/);
  await act(async () => old.resolve(refused()));
  expect(view.queryByText("Old session refused")).toBeNull();
  expect(view.getByText(/Current token/)).toBeTruthy();
});

it.each(["builtin", "proxy"])("keeps a pending and displayed one-time token through ordinary %s session refreshes", async (mode) => {
  const minted = deferred<Response>();
  let csrfToken = inside.csrf_token;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json({ ...inside, auth_mode: mode, csrf_token: csrfToken });
    if (url.endsWith("/admin/tokens") && init?.method === "POST") return minted.promise;
    if (url.endsWith("/admin/tokens")) return Response.json({ tokens: [] });
    if (url.includes("/admin/roles")) return Response.json({ roles: [] });
    if (url.includes("/admin/audit")) return Response.json({ entries: [] });
    return Response.json(tree);
  }));
  const qc = client(true);
  qc.setQueryData(sessionQuery.queryKey, { ...inside, auth_mode: mode });
  const view = mount(qc, "/admin");
  const label = await view.findByPlaceholderText("label");
  fireEvent.change(label, { target: { value: "Current session token" } });
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([input, init]) => String(input).endsWith("/admin/tokens") && init?.method === "POST")).toBe(true));
  csrfToken = mode === "proxy" ? "rotated-during-mint" : inside.csrf_token;
  await act(async () => { await qc.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  await act(async () => minted.resolve(Response.json({ id: "current", plaintext: "current-session-secret" }, { status: 201 })));
  expect(await view.findByText(/current-session-secret/)).toBeTruthy();
  expect(view.getByPlaceholderText("label")).toBe(label);
  fireEvent.change(label, { target: { value: "Keep current draft" } });
  csrfToken = mode === "proxy" ? "rotated-after-mint" : inside.csrf_token;
  await act(async () => { await qc.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  expect(view.getByText(/current-session-secret/)).toBeTruthy();
  expect(view.getByPlaceholderText("label")).toBe(label); expect(label).toHaveProperty("value", "Keep current draft");
});

it("clears obsolete Admin no-access feedback only after a current-session mutation succeeds", async () => {
  let allowed = false;
  let csrfToken = inside.csrf_token;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json({ ...inside, auth_mode: "proxy", csrf_token: csrfToken });
    if (url.endsWith("/admin/tokens") && init?.method === "POST") return allowed ?
      Response.json({ id: "allowed", plaintext: "authorized-current-secret" }, { status: 201 }) :
      Response.json({ error: { code: "forbidden", message: "Mint is not allowed" } }, { status: 403 });
    if (url.endsWith("/admin/tokens")) return Response.json({ tokens: [] });
    if (url.includes("/admin/roles")) return Response.json({ roles: [] });
    if (url.includes("/admin/audit")) return Response.json({ entries: [] });
    return Response.json(tree);
  }));
  const qc = client(true);
  qc.setQueryData(sessionQuery.queryKey, { ...inside, auth_mode: "proxy" });
  const view = mount(qc, "/admin");
  const label = await view.findByPlaceholderText("label");
  fireEvent.change(label, { target: { value: "Retained permission retry" } });
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await view.findByText("You don't have access to this area.");
  expect(label).toHaveProperty("value", "Retained permission retry");
  csrfToken = "permission-refresh";
  await act(async () => { await qc.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  expect(view.getByText("You don't have access to this area.")).toBeTruthy();
  expect(view.getByPlaceholderText("label")).toBe(label);
  allowed = true;
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await view.findByText(/authorized-current-secret/);
  expect(view.queryByText("You don't have access to this area.")).toBeNull();
  expect(view.getByPlaceholderText("label")).toBe(label);
});

it.each([false, true])("does not republish a pending old-session minted token after sign-out (same-user sign-in: %s)", async (signInAgain) => {
  let authenticated = true;
  const minted = deferred<Response>();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(authenticated ? inside : out);
    if (url.endsWith("/logout")) { authenticated = false; return new Response(null, { status: 204 }); }
    if (url.endsWith("/login")) { authenticated = true; return Response.json({}); }
    if (url.endsWith("/admin/tokens") && init?.method === "POST") return minted.promise;
    if (url.endsWith("/admin/tokens")) return Response.json({ tokens: [] });
    if (url.includes("/admin/roles")) return Response.json({ roles: [] });
    if (url.includes("/admin/audit")) return Response.json({ entries: [] });
    if (url.includes("/admin/users")) return Response.json({ users: [] });
    return Response.json(tree);
  }));
  const qc = client(true); const view = mount(qc, "/admin");
  fireEvent.change(await view.findByPlaceholderText("label"), { target: { value: "Keep label draft" } });
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([input, init]) => String(input).endsWith("/admin/tokens") && init?.method === "POST")).toBe(true));
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  await view.findByRole("form", { name: "Sign in" });
  if (signInAgain) {
    await login(view);
    await view.findByRole("button", { name: "Sign out" });
  }
  await act(async () => minted.resolve(Response.json({ id: "old", plaintext: "previous-session-secret" }, { status: 201 })));
  expect(view.queryByText(/previous-session-secret/)).toBeNull();
  expect(view.getByPlaceholderText("label")).toHaveProperty("value", "Keep label draft");
});

it("invalidates a pending mint across batched logout and same-user login without remounting its form", async () => {
  const minted = deferred<Response>();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(inside);
    if (url.endsWith("/admin/tokens") && init?.method === "POST") return minted.promise;
    if (url.endsWith("/admin/tokens")) return Response.json({ tokens: [] });
    if (url.includes("/admin/roles")) return Response.json({ roles: [] });
    if (url.includes("/admin/audit")) return Response.json({ entries: [] });
    if (url.includes("/admin/users")) return Response.json({ users: [] });
    return Response.json(tree);
  }));
  const qc = client(true); const view = mount(qc, "/admin");
  const label = await view.findByPlaceholderText("label");
  fireEvent.change(label, { target: { value: "Keep through batched auth" } });
  fireEvent.click(view.getByRole("button", { name: "Mint" }));
  await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([input, init]) => String(input).endsWith("/admin/tokens") && init?.method === "POST")).toBe(true));
  await act(async () => {
    qc.setQueryData(sessionQuery.queryKey, out);
    qc.setQueryData(sessionQuery.queryKey, inside);
  });
  await act(async () => minted.resolve(Response.json({ id: "old", plaintext: "batched-old-session-secret" }, { status: 201 })));
  expect(view.queryByText(/batched-old-session-secret/)).toBeNull();
  expect(view.getByPlaceholderText("label")).toBe(label);
  expect(label).toHaveProperty("value", "Keep through batched auth");
});
