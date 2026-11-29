import { notifyManager, onlineManager, QueryClient, QueryClientProvider, QueryObserver } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { act, fireEvent, render, waitFor, within } from "@testing-library/react";
import { EditorView } from "@codemirror/view";
import { afterEach, expect, it, vi } from "vitest";
import { clearCsrfToken, csrfToken, MutationSessionChangedError, withCsrf } from "../api/csrf";
import { pageByPathQuery, pageHtmlQuery, pageQuery, sessionQuery, treeQuery } from "../api/queries";
import type { SessionResponse, TreeResponse } from "../api/types";
import { createAppRouter } from "../router";
import { useAdminReadLifetime } from "../api/adminReadLifetime";
import { getJson } from "../api/client";
import { AuthControls } from "../components/AuthControls";
import { observeTransportSession, subscribeSessionObservations } from "../api/sessionObservation";

const signedOut: SessionResponse = { authenticated: false, username: null, csrf_token: null, auth_mode: "builtin" };
const signedIn: SessionResponse = { authenticated: true, username: "reader", csrf_token: "fresh-token", auth_mode: "builtin" };
const tree: TreeResponse = { roots: [{ root: "docs", primary: true, available: true, editable: true,
  tree: { type: "folder", name: "", title: null, description: null, path: "", url: "/docs", page_count: 0, children: [] } }] };

function mount(session = signedOut, initialEntry = "/docs", prime: (client: QueryClient) => void = () => {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(sessionQuery.queryKey, session);
  if (initialEntry !== "/") client.setQueryData(treeQuery.queryKey, tree);
  prime(client);
  const history = createMemoryHistory({ initialEntries: [initialEntry] });
  const router = createAppRouter(client, history);
  return { ...render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>), client, history };
}

afterEach(() => { vi.unstubAllGlobals(); clearCsrfToken(); notifyManager.setScheduler((callback) => setTimeout(callback, 0)); });

function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>((done) => { resolve = done; }); return { promise, resolve }; }
const loginTimeout = "Sign-in timed out. It may have completed. Retry session to check access.";
const tick = (ms = 0) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });

it("Retry session clears an unsubmitted password when external authentication hides the login form", async () => {
  const authenticated = { ...signedIn, username: "019a0000-0000-7000-8000-000000000002" };
  let current = signedOut; let unavailable = false; let logins = 0;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/login")) { logins++; throw new Error("No login submitted"); }
    if (url.endsWith("/session")) {
      if (unavailable) throw new TypeError("Verification unavailable");
      return Response.json(current);
    }
    return Response.json(tree);
  }));
  const view = mount();
  try {
    fireEvent.change(await view.findByLabelText("Username"), { target: { value: "Keep username" } });
    fireEvent.change(view.getByLabelText("Password"), { target: { value: "Unsubmitted password" } });
    unavailable = true;
    await act(async () => { await view.client.refetchQueries({ queryKey: sessionQuery.queryKey }); });
    const retry = await view.findByRole("button", { name: "Retry session" });
    current = authenticated; unavailable = false;
    fireEvent.click(retry);
    await waitFor(() => expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(authenticated));
    await view.findByText("Signed in.");
    expect(view.container.textContent).not.toContain(authenticated.username);
    await waitFor(() => expect(view.client.isFetching()).toBe(0));
    expect(view.queryByLabelText("Password")).toBeNull();
    current = signedOut;
    await act(async () => { observeTransportSession(current); view.client.setQueryData(sessionQuery.queryKey, current); });
    expect(await view.findByLabelText("Password")).toHaveProperty("value", "");
    expect(view.getByLabelText("Username")).toHaveProperty("value", "Keep username");
    expect(logins).toBe(0);
  } finally { view.unmount(); view.client.clear(); }
});

it.each([400, 404])("keeps cold editor %s handling without another page's buffer", async (status) => {
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(signedOut);
    if (url.includes("/by-path/")) return Response.json({ error: { code: "not_found", message: "Unavailable" } }, { status });
    return Response.json(tree);
  }));
  const view = mount(signedOut, "/docs/missing?mode=edit", (qc) => qc.setQueryData(pageByPathQuery("extra/note").queryKey, { ...recoveredPage, root: "extra" }));
  try {
    await view.findByRole("heading", { name: "Page not found" });
    expect(view.container.querySelector(".cm-editor")).toBeNull();
  } finally { view.unmount(); view.client.clear(); }
});

it.each([[401, 400], [401, 404], [403, 400], [403, 404]])(
  "keeps the same unsaved editor through retained %s then sign-in recovery %s", async (denied, recoveryStatus) => {
    notifyManager.setScheduler((callback) => queueMicrotask(callback));
    let authenticated = false; let status = 200; let logins = 0; let puts = 0; let reads = 0;
    const page = { ...recoveredPage, content_hash: `sha256:${Array.from(new Uint8Array(await crypto.subtle.digest(
      "SHA-256", new TextEncoder().encode(recoveredPage.markdown),
    ))).map((byte) => byte.toString(16).padStart(2, "0")).join("")}` };
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (init?.method === "PUT") { puts++; throw new Error("No automatic save"); }
      if (url.endsWith("/login")) { logins++; authenticated = true; status = recoveryStatus; return Response.json({}); }
      if (url.endsWith("/session")) return Response.json(authenticated ? signedIn : signedOut);
      if (url.includes("/by-path/")) {
        reads++;
        return status === 200 ? Response.json(page) : Response.json({ error: { code: "read_refused", message: "Current page unavailable" } }, { status });
      }
      if (url.endsWith("/preview")) return Response.json({ html: "", headings: [] });
      return Response.json(tree);
    }));
    const route = "/docs/note?mode=edit";
    const view = mount(signedOut, route, (qc) => qc.setQueryData(pageByPathQuery("docs/note").queryKey, page));
    try {
      const dom = await waitFor(() => { const node = view.container.querySelector<HTMLElement>(".cm-editor"); expect(node).toBeTruthy(); return node!; });
      const editor = EditorView.findFromDOM(dom)!;
      await act(async () => editor.dispatch({ changes: { from: editor.state.doc.length, insert: " Unsaved recovery draft." } }));
      const buffer = editor.state.doc.toString();
      status = denied;
      await act(async () => { await view.client.refetchQueries({ queryKey: pageByPathQuery("docs/note").queryKey }); });
      await view.findByText(denied === 401 ? /Sign in to refresh this page/ : /Access to this page was denied/);
      expect(view.container.querySelector(".cm-editor")).toBe(dom);
      enterSignIn(within(view.container));
      await waitFor(() => expect(view.client.getQueryState(pageByPathQuery("docs/note").queryKey)?.error).toMatchObject({ status: recoveryStatus }));
      expect(view.container.querySelector(".cm-editor")).toBe(dom);
      expect(EditorView.findFromDOM(dom)).toBe(editor);
      expect(editor.state.doc.toString()).toBe(buffer);
      expect(view.getByRole("button", { name: "Retry page" }).closest("[role=alert]")?.textContent).toContain("Could not refresh this page");
      expect(view.history.location.href).toBe(route);
      expect(logins).toBe(1); expect(reads).toBe(2); expect(puts).toBe(0);
    } finally { view.unmount(); view.client.clear(); }
  },
);

it("recovers Account after Save's CSRF read retires the first uncached session without replaying the draft", async () => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  clearCsrfToken();
  const first = deferred<Response>();
  let firstSignal: AbortSignal | undefined;
  let sessionReads = 0;
  const writes: { url: string; method: string; body: BodyInit | null | undefined }[] = [];
  const markdown = "# Note\n\nRetained document.\n";
  const hash = `sha256:${Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(markdown))))
    .map((byte) => byte.toString(16).padStart(2, "0")).join("")}`;
  const page = { id: "01970000-0000-7000-8000-00000000fa05", root: "docs", path: "note.md", slug: "note", url: "/docs/note",
    title: "Note", markdown, frontmatter: {}, content_hash: hash, id_materialized: true, commit: null,
    citation: { page_id: "01970000-0000-7000-8000-00000000fa05", heading_id: null, path: "note.md", content_hash: hash, commit: null, uri: "plainbase://note" } };
  const html = { ...page, html: "<p>Retained document.</p>", headings: [] };
  const observations: (string | null | undefined)[] = [];
  const stop = subscribeSessionObservations((observation) => observations.push(observation.session?.username));
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) {
      if (++sessionReads === 1) { firstSignal = init?.signal as AbortSignal; return first.promise; }
      return Response.json(signedIn);
    }
    if (init?.method === "PUT") {
      writes.push({ url, method: init.method, body: init.body });
      return Response.json({ error: { code: "forbidden", message: "Save denied" } }, { status: 403 });
    }
    if (url.endsWith("/preview")) return Response.json({ html: "", headings: [] });
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    if (url.includes("/tree")) return Response.json(tree);
    return Response.json(url.includes("/html") ? html : page);
  }));
  const route = "/docs/note?mode=edit";
  const view = mount(signedIn, route, (client) => {
    client.setDefaultOptions({ queries: { retry: false, refetchOnWindowFocus: false } });
    client.removeQueries({ queryKey: sessionQuery.queryKey });
    client.setQueryData(pageByPathQuery("docs/note").queryKey, page);
    client.setQueryData(pageQuery(page.id, "docs").queryKey, page);
    client.setQueryData(pageHtmlQuery(page.id, "docs").queryKey, html);
  });
  try {
    const dom = await waitFor(() => {
      const found = view.container.querySelector<HTMLElement>(".cm-editor"); expect(found).toBeTruthy(); return found!;
    });
    const editor = EditorView.findFromDOM(dom)!;
    await waitFor(() => expect(firstSignal).toBeDefined());
    // Observe the owned query rejection before real transport retirement cancels it.
    const initialQuery = view.client.getQueryCache().find({ queryKey: sessionQuery.queryKey })!;
    const settledInitial = initialQuery.promise!.catch(() => undefined);
    expect(initialQuery.state.fetchStatus).toBe("fetching");
    expect(view.queryByRole("region", { name: "Account" })).toBeNull();
    await act(async () => editor.dispatch({ changes: { from: editor.state.doc.length, insert: "Unsaved editor draft." } }));
    const draft = editor.state.doc.toString();
    fireEvent.click(view.getByRole("button", { name: /^Save/ }));
    await view.findByText("Save denied");
    await settledInitial;
    expect(firstSignal?.aborted).toBe(true);
    expect(initialQuery.state).toMatchObject({ status: "pending", fetchStatus: "idle", data: undefined, error: null });
    expect(sessionReads).toBe(2);
    expect(writes).toEqual([{ url: `/api/v1/pages/${page.id}?root=docs`, method: "PUT", body: draft }]);
    const account = view.getByRole("region", { name: "Account" });
    expect(within(account).getByRole("alert").textContent).toContain("Could not check sign-in. Your open drafts are still here.");
    expect(within(account).getByRole("button", { name: "Retry session" })).toHaveProperty("disabled", false);
    fireEvent.click(within(account).getByRole("button", { name: "Retry session" }));
    await view.findByRole("button", { name: "Sign out" });
    await waitFor(() => expect(view.client.getQueryState(sessionQuery.queryKey)).toMatchObject({ status: "success", fetchStatus: "idle", data: signedIn }));
    expect(sessionReads).toBe(3);
    await act(async () => first.resolve(Response.json({ ...signedIn, username: "stale-reader", csrf_token: "stale-token" })));
    expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(signedIn);
    expect(observations).not.toContain("stale-reader");
    expect(EditorView.findFromDOM(view.container.querySelector<HTMLElement>(".cm-editor")!)).toBe(editor);
    expect(editor.state.doc.toString()).toBe(draft);
    expect(view.history.location.href).toBe(route);
    expect(writes).toEqual([{ url: `/api/v1/pages/${page.id}?root=docs`, method: "PUT", body: draft }]);
  } finally {
    await act(async () => first.resolve(Response.json(signedOut)));
    view.unmount(); view.client.clear(); stop();
  }
});

it.each(["paused", "404"])("keeps an uncached %s session quiet", async (kind) => {
  if (kind === "paused") onlineManager.setOnline(false);
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => String(input).endsWith("/session")
    ? new Response(null, { status: 404 }) : Response.json(tree)));
  const view = mount(signedOut, "/docs", (client) => client.removeQueries({ queryKey: sessionQuery.queryKey }));
  try {
    await waitFor(() => expect(view.client.getQueryState(sessionQuery.queryKey)).toMatchObject(kind === "paused"
      ? { status: "pending", fetchStatus: "paused" } : { status: "error", fetchStatus: "idle" }));
    expect(view.queryByRole("region", { name: "Account" })).toBeNull();
  } finally {
    view.unmount(); await view.client.cancelQueries(); view.client.clear(); onlineManager.setOnline(true);
  }
});

it("bounds a held real sign-in, releases its fence and preserves timeout feedback after a late response", async () => {
  const held = deferred<Response>(); let signal: AbortSignal | undefined; let posts = 0;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (String(input).endsWith("/login")) { posts++; signal = init?.signal as AbortSignal; return held.promise; }
    return Response.json(String(input).endsWith("/session") ? signedOut : tree);
  }));
  const view = mount();
  await view.findByRole("form", { name: "Sign in" });
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    fireEvent.change(view.getByLabelText("Username"), { target: { value: "reader" } });
    fireEvent.change(view.getByLabelText("Password"), { target: { value: "secret" } });
    fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
    await tick(29_999);
    expect(view.getByRole("button", { name: "Signing in…" })).toHaveProperty("disabled", true);
    const send = vi.fn(async () => new Response(null, { status: 204 }));
    await expect(withCsrf(send)).rejects.toBeInstanceOf(MutationSessionChangedError);
    expect(send).not.toHaveBeenCalled();
    await tick(1);
    expect(view.getByRole("alert").textContent).toContain(loginTimeout);
    expect(signal?.aborted).toBe(true);
    expect(view.getByLabelText("Password")).toHaveProperty("value", "");
    expect(view.getByLabelText("Username")).toHaveProperty("value", "reader");
    expect(view.getByRole("button", { name: "Retry session" })).toHaveProperty("disabled", false);
    await act(async () => held.resolve(Response.json({})));
    await tick();
    expect(view.getByRole("alert").textContent).toContain(loginTimeout);
    expect(posts).toBe(1);
    fireEvent.click(view.getByRole("button", { name: "Retry session" }));
    await tick();
    expect(view.queryByRole("alert")).toBeNull();
    await withCsrf(send); expect(send).toHaveBeenCalledTimes(1);
  } finally {
    await act(async () => held.resolve(Response.json({})));
    view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers();
  }
});

it.each([401, 403, 503])("retains authored folder metadata and its exact draft with an explicit rooted retry after %s", async (status) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  const page = { id: "01970000-0000-7000-8000-00000000fa04", root: "notes", path: "index.md", slug: "index", url: "/notes/index",
    title: "Notes home", markdown: "Authored folder text.", frontmatter: {}, content_hash: "sha256:landing", id_materialized: true, commit: null };
  const landingTree: TreeResponse = { roots: [{ ...tree.roots[0], root: "notes", tree: { ...tree.roots[0].tree, url: "/notes", page_count: 1,
    children: [{ type: "page", id: page.id, path: page.path, slug: "index", title: page.title, url: page.url, status: "active", updated: null }] } }] };
  let failing = false; let retrying = false; let release!: (value: Response) => void; let started!: () => void;
  const held = new Promise<Response>((done) => { release = done; });
  const retryStarted = new Promise<void>((done) => { started = done; });
  const metadataUrls: string[] = []; const writes: string[] = []; let htmlReads = 0;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (init?.method === "POST" || init?.method === "PUT") { writes.push(url); throw new Error("No write expected"); }
    if (url.endsWith("/session")) return Response.json(signedIn);
    if (url.includes("/tree")) return Response.json(landingTree);
    if (url.includes("/by-path")) return Response.json({ error: { code: "not_found" } }, { status: 404 });
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    if (url.includes("/html")) { htmlReads++; return Response.json({ ...page, html: '<p data-pb-src="0-21">Authored folder text.</p>', headings: [] }); }
    metadataUrls.push(url);
    if (retrying) { started(); return held; }
    return failing ? Response.json({ error: { code: "unavailable", message: "Metadata refused" } }, { status }) : Response.json(page);
  }));
  const view = mount(signedIn, "/notes", (client) => client.setQueryData(treeQuery.queryKey, landingTree));
  await view.findByText("Authored folder text.");
  const key = pageQuery(page.id, "notes").queryKey;
  await waitFor(() => expect(view.client.getQueryState(key)?.status).toBe("success"));
  const article = view.container.querySelector("[data-pb-page-article]");
  fireEvent.click(await view.findByRole("button", { name: "Start a discussion" }));
  const composer = await view.findByRole("textbox", { name: "Comment" });
  fireEvent.change(composer, { target: { value: "Keep authored landing draft" } });
  const htmlCount = htmlReads;
  try {
    failing = true;
    await act(async () => { await view.client.refetchQueries({ queryKey: key }); });
    expect(view.client.getQueryState(key)?.status).toBe("error");
    expect(view.client.getQueryState(pageHtmlQuery(page.id, "notes").queryKey)?.status).toBe("success");
    const notice = view.getByRole("alert");
    expect(notice.textContent).toContain(status === 401 ? "Sign in to refresh this page." : status === 403 ? "Access to this page was denied." : "Could not refresh this page.");
    expect(view.container.querySelectorAll("[data-pb-cached-read]")).toHaveLength(1);
    expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
    expect(view.getByRole("textbox", { name: "Comment" })).toBe(composer); expect(composer).toHaveProperty("value", "Keep authored landing draft");
    expect(view.getByRole("button", { name: "Create discussion" })).toHaveProperty("disabled", false);
    expect(view.getByRole("link", { name: "Edit this page" })).toBeTruthy();
    expect(writes).toEqual([]);
    retrying = true;
    await act(async () => { fireEvent.click(view.getByRole("button", { name: "Retry page" })); await retryStarted; });
    expect(view.getByRole("button", { name: "Retry page" })).toHaveProperty("disabled", true);
    expect(metadataUrls).toEqual(Array(3).fill(`/api/v1/pages/${page.id}?root=notes`));
    expect(htmlReads).toBe(htmlCount); expect(writes).toEqual([]);
  } finally {
    await act(async () => { release(Response.json(page)); });
  }
  await waitFor(() => expect(view.queryByRole("button", { name: "Retry page" })).toBeNull());
  expect(view.client.getQueryState(key)?.status).toBe("success");
  expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
  expect(view.getByRole("textbox", { name: "Comment" })).toBe(composer); expect(composer).toHaveProperty("value", "Keep authored landing draft");
  expect(view.container.querySelectorAll("[data-pb-cached-read]")).toHaveLength(0); expect(writes).toEqual([]);
});

it.each(["independent GET", "login"])("retains the article and exact draft node when real logout fails both metadata and HTML, with %s recovery", async (recovery) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  let authenticated = true; let contentRecovered = false; let metadataRecovered = false;
  const writes: string[] = [];
  const page = { id: "01970000-0000-7000-8000-00000000fa02", root: "docs", path: "note.md", slug: "note", url: "/docs/note",
    title: "Note", markdown: "Retained article.", frontmatter: {}, content_hash: "sha256:cached", id_materialized: true, commit: null };
  const html = { ...page, html: '<p data-pb-src="0-17">Retained article.</p>', headings: [] };
  const failed = () => Response.json({ error: { code: "unauthorized", message: "Sign in" } }, { status: 401 });
  let retryStarted = false; let finishRetry!: (response: Response) => void;
  const retry = new Promise<Response>((resolve) => { finishRetry = resolve; });
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(authenticated ? signedIn : signedOut);
    if (url.endsWith("/logout")) { authenticated = false; return new Response(null, { status: 204 }); }
    if (url.endsWith("/login")) { authenticated = true; return Response.json({ csrf_token: "fresh-token" }); }
    if (url.includes("/discussions") && init?.method === "POST") { writes.push(url); throw new Error("No discussion write expected"); }
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    if (url.includes("/html")) {
      if (contentRecovered) { retryStarted = true; return retry; }
      return authenticated ? Response.json(html) : failed();
    }
    if (url.includes("/tree")) return Response.json(tree);
    return authenticated || metadataRecovered ? Response.json(page) : failed();
  }));
  const metadataKey = pageByPathQuery("docs/note").queryKey;
  const htmlKey = pageHtmlQuery(page.id, "docs").queryKey;
  const view = mount(signedIn, "/docs/note");
  await view.findByText("Retained article.");
  const article = view.container.querySelector("[data-pb-page-article]");
  fireEvent.click(await view.findByRole("button", { name: "Start a discussion" }));
  const composer = await view.findByRole("textbox", { name: "Comment" });
  fireEvent.change(composer, { target: { value: "Keep exact discussion draft" } });
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  await view.findByRole("form", { name: "Sign in" });
  await act(async () => { await Promise.all([metadataKey, htmlKey].map((queryKey) => view.client.invalidateQueries({ queryKey }))); });
  expect(view.client.getQueryState(metadataKey)?.status).toBe("error");
  expect(view.client.getQueryState(htmlKey)?.status).toBe("error");
  expect(view.getByText("Retained article.")).toBeTruthy();
  expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
  expect(view.getByRole("textbox", { name: "Comment" })).toBe(composer);
  expect(composer).toHaveProperty("value", "Keep exact discussion draft");
  expect(view.getByRole("button", { name: "Create discussion" })).toHaveProperty("disabled", true);
  expect(view.getAllByRole("alert").filter((node) => node.hasAttribute("data-pb-cached-read"))).toHaveLength(2);
  if (recovery === "login") {
    fireEvent.change(view.getByLabelText("Username"), { target: { value: "reader" } });
    fireEvent.change(view.getByLabelText("Password"), { target: { value: "password" } });
    fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
    await view.findByRole("button", { name: "Sign out" });
    await waitFor(() => {
      expect(view.client.getQueryState(metadataKey)?.status).toBe("success");
      expect(view.client.getQueryState(htmlKey)?.status).toBe("success");
      expect(view.container.querySelectorAll("[data-pb-cached-read]")).toHaveLength(0);
    });
    expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
    expect(view.getByRole("textbox", { name: "Comment" })).toBe(composer);
    expect(composer).toHaveProperty("value", "Keep exact discussion draft");
    expect(view.getByRole("button", { name: "Create discussion" })).toHaveProperty("disabled", false);
    expect(writes).toEqual([]);
    return;
  }
  contentRecovered = true;
  fireEvent.click(view.getByRole("button", { name: "Retry page content" }));
  try {
    await waitFor(() => expect(retryStarted).toBe(true));
    expect(view.getByRole("button", { name: "Retry page content" })).toHaveProperty("disabled", true);
    expect(view.getByRole("button", { name: "Create discussion" })).toHaveProperty("disabled", true);
    expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
  } finally {
    await act(async () => finishRetry(Response.json({ ...html, content_hash: "sha256:recovered", html: "<p>Recovered article.</p>" })));
  }
  await view.findByText("Recovered article.");
  expect(view.queryByRole("button", { name: "Retry page content" })).toBeNull();
  expect(view.getByRole("button", { name: "Retry page" })).toBeTruthy();
  expect(view.client.getQueryState(metadataKey)?.status).toBe("error");
  expect(view.client.getQueryState(htmlKey)?.status).toBe("success");
  expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
  expect(view.getByRole("textbox", { name: "Comment" })).toBe(composer);
  expect(composer).toHaveProperty("value", "Keep exact discussion draft");
  metadataRecovered = true;
  fireEvent.click(view.getByRole("button", { name: "Retry page" }));
  await waitFor(() => expect(view.client.getQueryState(metadataKey)?.status).toBe("success"));
  expect(view.container.querySelectorAll("[data-pb-cached-read]")).toHaveLength(0);
  expect(writes).toEqual([]);
});

it.each([403, 429, 503, "network"] as const)("retains HTML after %s without source authority through failed retry, restoring it only on success", async (failure) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  let failing = false; let recovered = false; let reads = 0; const writes: string[] = [];
  const page = { id: "01970000-0000-7000-8000-00000000fa03", root: "docs", path: "note.md", url: "/docs/note",
    title: "Note", markdown: "Cached source.", frontmatter: {}, content_hash: "sha256:cached", id_materialized: true, commit: null };
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (init?.method === "POST") { writes.push(url); throw new Error("No write or passage preview expected"); }
    if (url.endsWith("/session")) return Response.json(signedIn);
    if (url.includes("/html")) {
      reads++;
      if (failing) {
        if (failure === "network") throw new TypeError("offline");
        return Response.json({ error: { code: "unavailable", message: "HTML read refused" } }, { status: failure });
      }
      return Response.json({ ...page, content_hash: recovered ? "sha256:recovered" : page.content_hash,
        html: recovered ? '<p data-pb-src="0-17">Recovered source.</p>' : '<p data-pb-src="0-14">Cached source.</p>', headings: [] });
    }
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    if (url.includes("/tree")) return Response.json(tree);
    return Response.json(page);
  }));
  const view = mount(signedIn, "/docs/note");
  const text = (await view.findByText("Cached source.")).firstChild!;
  const article = view.container.querySelector("[data-pb-page-article]");
  const selection = window.getSelection()!; const range = document.createRange(); range.selectNodeContents(text);
  selection.removeAllRanges(); selection.addRange(range); fireEvent(document, new Event("selectionchange"));
  const htmlKey = pageHtmlQuery(page.id, "docs").queryKey;
  failing = true;
  await act(async () => { await view.client.invalidateQueries({ queryKey: htmlKey }); });
  expect(view.client.getQueryState(htmlKey)?.status).toBe("error");
  expect(view.client.getQueryState(pageByPathQuery("docs/note").queryKey)?.status).toBe("success");
  expect(view.getByText("Cached source.")).toBeTruthy();
  expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
  const start = await view.findByRole("button", { name: "Start a discussion" });
  expect(start).toHaveProperty("disabled", true);
  // Exercise the actual current callback as well as the rendered disabled state.
  act(() => { Object.entries(start).find(([key]) => key.startsWith("__reactProps$"))![1].onClick(); });
  expect(view.queryByRole("textbox", { name: "Comment" })).toBeNull();
  expect(view.queryByRole("link", { name: "Edit this page" })).toBeNull();
  const notice = view.getByRole("alert"); expect(notice.textContent).toContain("Showing an earlier copy");
  if (failure === 403) expect(notice.textContent).toContain("Access to this page content was denied");
  if (failure === 429) expect(notice.textContent).toContain("limiting requests");
  fireEvent.click(view.getByRole("button", { name: "Retry page content" }));
  await waitFor(() => expect(reads).toBe(3));
  await waitFor(() => expect(view.client.isFetching({ queryKey: htmlKey })).toBe(0));
  expect(view.client.getQueryState(htmlKey)?.status).toBe("error");
  expect(start).toHaveProperty("disabled", true);
  expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
  failing = false; recovered = true;
  fireEvent.click(view.getByRole("button", { name: "Retry page content" }));
  await view.findByText("Recovered source.");
  expect(view.client.getQueryState(htmlKey)?.status).toBe("success");
  expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
  expect(view.queryByRole("button", { name: "Retry page content" })).toBeNull();
  expect(start).toHaveProperty("disabled", false);
  expect(view.getByRole("link", { name: "Edit this page" })).toBeTruthy();
  selection.removeAllRanges();
  fireEvent.click(start);
  const composer = await view.findByRole("textbox", { name: "Comment" });
  fireEvent.change(composer, { target: { value: "Recovered explicit draft" } });
  expect(view.getByRole("button", { name: "Create discussion" })).toHaveProperty("disabled", false);
  expect(writes).toEqual([]);
});

it.each([false, true].flatMap((cached) => [404, 409, 408, 503].filter((status) => !cached || ![408, 503].includes(status)).map((status) => ({ cached, status }))))(
  "keeps the HTML error surface for status $status (cached: $cached)", async ({ cached, status }) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  let failing = !cached;
  const page = { id: "01970000-0000-7000-8000-00000000fa04", root: "docs", path: "note.md", url: "/docs/note",
    title: "Note", markdown: "Identity scoped source.", frontmatter: {}, content_hash: "sha256:identity", id_materialized: true, commit: null };
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.includes("/html")) return failing ? Response.json({ error: { code: status === 409 ? "ambiguous_page_id" : "unavailable", message: "HTML identity failure" } }, { status }) :
      Response.json({ ...page, html: "<p>Identity scoped source.</p>", headings: [] });
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    if (url.endsWith("/session")) return Response.json(signedIn);
    if (url.includes("/tree")) return Response.json(tree);
    return Response.json(page);
  }));
  const view = mount(signedIn, "/docs/note");
  const htmlKey = pageHtmlQuery(page.id, "docs").queryKey;
  if (cached) {
    await view.findByText("Identity scoped source.");
    failing = true;
    await act(async () => { await view.client.invalidateQueries({ queryKey: htmlKey }); });
  }
  if (status === 404) await waitFor(() => expect(view.container.querySelector("[data-pb-not-found]")).toBeTruthy());
  else await view.findByText("HTML identity failure");
  expect(view.client.getQueryState(htmlKey)?.status).toBe("error");
  expect(view.container.querySelector("[data-pb-page-article]")).toBeNull();
  expect(view.container.querySelector("[data-pb-cached-read]")).toBeNull();
  expect(view.queryByText("Identity scoped source.")).toBeNull();
  expect(view.queryByRole("link", { name: "Edit this page" })).toBeNull();
  if (!cached) expect(view.container.querySelector("[data-pb-discussion-panel]")).toBeNull();
});

it.each([false, true])("keeps an initial uncached metadata 408 on the error surface (permalink: %s)", async (permalink) => {
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(signedIn);
    if (url.includes("/tree")) return Response.json(tree);
    return Response.json({ error: { code: "timeout", message: "Initial read timed out" } }, { status: 408 });
  }));
  const view = mount(signedIn, permalink ? "/p/docs/01970000-0000-7000-8000-00000000fa08" : "/docs/note");
  await view.findByText("Initial read timed out");
  expect(view.container.querySelector("[data-pb-page-article]")).toBeNull();
  expect(view.container.querySelector("[data-pb-cached-read]")).toBeNull();
  expect(view.queryByRole("textbox", { name: "Comment" })).toBeNull();
});

it.each([false, true])("retains the exact discussion composer across real metadata 408 and explicit GET recovery (permalink: %s)", async (permalink) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  let failing = false; let metadataReads = 0; const writes: string[] = [];
  const page = { id: "01970000-0000-7000-8000-00000000fa08", root: "docs", path: "note.md", url: permalink ? null : "/docs/note",
    title: "Note", markdown: "Timeout retained source.", frontmatter: {}, content_hash: "sha256:timeout", id_materialized: true, commit: null };
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (init?.method && init.method !== "GET") { writes.push(url); throw new Error("No writes expected"); }
    if (url.endsWith("/session")) return Response.json(signedIn);
    if (url.includes("/tree")) return Response.json(tree);
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    if (url.includes("/html")) return Response.json({ ...page, html: "<p>Timeout retained source.</p>", headings: [] });
    metadataReads++;
    return failing ? Response.json({ error: { code: "timeout", message: "Read timed out" } }, { status: 408 }) : Response.json(page);
  }));
  const key = permalink ? pageQuery(page.id, "docs").queryKey : pageByPathQuery("docs/note").queryKey;
  const view = mount(signedIn, permalink ? `/p/docs/${page.id}` : "/docs/note");
  await view.findByText("Timeout retained source.");
  fireEvent.click(await view.findByRole("button", { name: "Start a discussion" }));
  const composer = await view.findByRole("textbox", { name: "Comment" });
  fireEvent.change(composer, { target: { value: "Keep my timeout draft" } });
  failing = true;
  await act(async () => { await view.client.refetchQueries({ queryKey: key }); });
  expect(view.client.getQueryState(key)?.status).toBe("error");
  expect(view.getByRole("textbox", { name: "Comment" })).toBe(composer);
  expect(composer).toHaveProperty("value", "Keep my timeout draft");
  expect(view.container.querySelector("[data-pb-cached-read]")?.textContent).toMatch(/Showing an earlier copy/);
  const reads = metadataReads; failing = false;
  fireEvent.click(view.getByRole("button", { name: "Retry page" }));
  await waitFor(() => expect(view.client.getQueryState(key)?.status).toBe("success"));
  expect(metadataReads).toBeGreaterThan(reads);
  expect(view.getByRole("textbox", { name: "Comment" })).toBe(composer);
  expect(composer).toHaveProperty("value", "Keep my timeout draft");
  expect(view.container.querySelector("[data-pb-cached-read]")).toBeNull(); expect(writes).toEqual([]);
});

it("shows builtin sign-in with labelled fields beside the existing document outlet", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => Response.json(tree)));
  const view = mount();
  expect(await view.findByRole("form", { name: "Sign in" })).toBeTruthy();
  expect(view.getByLabelText("Username")).toBeTruthy();
  expect(view.getByLabelText("Password").getAttribute("type")).toBe("password");
  expect(view.container.querySelector("[data-pb-main]")).toBeTruthy();
});

it.each(["editor", "discussion", "permalink discussion"].flatMap((kind) => ["401", "403", "429", "network"].map((failure) => ({ kind, failure }))))(
  "retains the real unsaved $kind buffer through logout, $failure refetch and login", async ({ kind, failure }) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  let authenticated = true;
  const markdown = "# Note\n\nRetained document.\n";
  const hash = `sha256:${Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(markdown))))
    .map((byte) => byte.toString(16).padStart(2, "0")).join("")}`;
  const page = { id: "01970000-0000-7000-8000-00000000fa01", root: "docs", path: "note.md", slug: "note", url: kind.startsWith("permalink") ? null : "/docs/note",
    title: "Note", markdown, frontmatter: {}, content_hash: hash, id_materialized: true, commit: null,
    citation: { page_id: "01970000-0000-7000-8000-00000000fa01", heading_id: null, path: "note.md", content_hash: hash, commit: null, uri: "plainbase://note" } };
  const html = { ...page, html: "<p>Retained document.</p>", headings: [] };
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(authenticated ? signedIn : signedOut);
    if (url.endsWith("/logout")) { authenticated = false; return new Response(null, { status: 204 }); }
    if (url.endsWith("/login")) { authenticated = true; return Response.json({ csrf_token: "fresh-token" }); }
    if (url.endsWith("/preview")) return Response.json({ html: "", headings: [] });
    if (!authenticated) {
      if (failure === "network") throw new TypeError("connection lost");
      return Response.json({ error: { code: failure === "429" ? "rate_limited" : "unauthorized", message: "Read refused" } }, { status: Number(failure) });
    }
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    if (url.includes("/html")) return Response.json(html);
    if (url.includes("/tree")) return Response.json(tree);
    return Response.json(page);
  }));
  const routePath = kind.startsWith("permalink") ? `/p/docs/${page.id}` : `/docs/note${kind === "editor" ? "?mode=edit" : ""}`;
  const readKey = kind.startsWith("permalink") ? pageQuery(page.id, "docs").queryKey : pageByPathQuery("docs/note").queryKey;
  const view = mount(signedIn, routePath, (client) => {
    client.setQueryData(pageByPathQuery("docs/note").queryKey, page);
    client.setQueryData(pageQuery(page.id, "docs").queryKey, page);
    client.setQueryData(pageHtmlQuery(page.id, "docs").queryKey, html);
  });
  let editor: EditorView | undefined;
  if (kind === "editor") {
    const dom = await waitFor(() => {
      const found = view.container.querySelector<HTMLElement>(".cm-editor"); expect(found).toBeTruthy(); return found!;
    });
    editor = EditorView.findFromDOM(dom)!;
    await act(async () => editor!.dispatch({ changes: { from: editor!.state.doc.length, insert: "Unsaved editor draft." } }));
  } else {
    fireEvent.click(await view.findByRole("button", { name: "Start a discussion" }));
    fireEvent.change(await view.findByRole("textbox", { name: "Comment" }), { target: { value: "Unsaved discussion draft." } });
  }
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  await view.findByRole("form", { name: "Sign in" });
  await act(async () => { await view.client.refetchQueries({ queryKey: readKey }); });
  expect(view.client.getQueryState(readKey)?.status).toBe("error");
  if (kind === "editor") {
    expect(view.container.querySelector(".cm-editor")?.textContent).toContain("Unsaved editor draft.");
    expect(EditorView.findFromDOM(view.container.querySelector<HTMLElement>(".cm-editor")!)).toBe(editor);
  } else expect(view.getByRole("textbox", { name: "Comment" })).toHaveProperty("value", "Unsaved discussion draft.");
  if (kind !== "editor") {
    expect(view.getByRole("alert").textContent).toMatch(/Showing an earlier copy/);
    if (failure === "403") expect(view.getByRole("alert").textContent).toContain("Access to this page was denied");
  }
  fireEvent.change(view.getByLabelText("Username"), { target: { value: "reader" } });
  fireEvent.change(view.getByLabelText("Password"), { target: { value: "correct-password" } });
  fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
  await view.findByRole("button", { name: "Sign out" });
  await waitFor(() => expect(view.client.getQueryState(readKey)?.status).toBe("success"));
  if (kind === "editor") {
    expect(view.container.querySelector(".cm-editor")?.textContent).toContain("Unsaved editor draft.");
    expect(EditorView.findFromDOM(view.container.querySelector<HTMLElement>(".cm-editor")!)).toBe(editor);
  } else expect(view.getByRole("textbox", { name: "Comment" })).toHaveProperty("value", "Unsaved discussion draft.");
  expect(view.container.querySelector("[data-pb-cached-read]")).toBeNull();
  expect(view.history.location.href).toBe(routePath);
});

it("clears rejected passwords, permits retry, refreshes the session and replaces cached CSRF only after sign-in", async () => {
  let authenticated = false;
  let attempts = 0;
  const requests: RequestInit[] = [];
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (String(input).endsWith("/session")) return Response.json(authenticated ? signedIn : signedOut);
    if (String(input).endsWith("/logout")) { authenticated = false; return new Response(null, { status: 204 }); }
    if (String(input).endsWith("/login")) {
      requests.push(init ?? {});
      attempts++;
      if (attempts === 1) return Response.json({ error: { code: "invalid_credentials", message: "Invalid username or password" } }, { status: 401 });
      authenticated = true;
      return Response.json({ csrf_token: "fresh-token" });
    }
    return Response.json(tree);
  }));
  expect(await csrfToken()).toBeNull();
  const view = mount();
  await view.findByRole("form", { name: "Sign in" });
  fireEvent.change(view.getByLabelText("Username"), { target: { value: "reader" } });
  fireEvent.change(view.getByLabelText("Password"), { target: { value: "wrong-password" } });
  fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
  expect((await view.findByRole("alert")).textContent).toContain("username or password");
  expect(view.getByLabelText("Password")).toHaveProperty("value", "");
  fireEvent.change(view.getByLabelText("Password"), { target: { value: "correct-password" } });
  fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
  expect(await view.findByRole("button", { name: "Sign out" })).toBeTruthy();
  expect(await csrfToken()).toBe("fresh-token");
  expect(JSON.parse(String(requests[1].body))).toEqual({ username: "reader", password: "correct-password" });
  expect(view.history.location.href).toBe("/docs");
  await waitFor(() => expect(view.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false));
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  expect(await view.findByLabelText("Username")).toHaveProperty("value", "");
  expect(view.getByLabelText("Password")).toHaveProperty("value", "");
});

it.each([
  [401, "The server refused sign-out. Retry session to check access."],
  [403, "The server refused sign-out. Retry session to check access."],
  [409, "The server refused sign-out. Retry session to check access."],
  [421, "Sign-out was refused for this connection. Retry session to check access."],
  [429, "Too many sign-out attempts. Wait a moment, then retry session to check access."],
  [503, "The server could not confirm sign-out. Try again later or retry session to check access."],
  [200, "Sign-out returned an unexpected response. Retry session to check access."],
  ["network", "Sign-out could not be confirmed. Check your connection and try again."],
] as const)("classifies actual logout %s while retaining drafts and retiring privileged authority", async (failure, message) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  let posts = 0;
  const page = { id: "01970000-0000-7000-8000-00000000fa05", root: "docs", path: "note.md", url: "/docs/note",
    title: "Note", markdown: "Logout article.", frontmatter: {}, content_hash: "sha256:logout", id_materialized: true, commit: null };
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(signedIn);
    if (url.endsWith("/logout")) {
      expect(init?.method).toBe("POST"); posts++;
      if (failure === "network") throw new TypeError("offline");
      return Response.json({ error: { code: "ordinary_refusal", message: "Untrusted body must not be rendered" } }, { status: failure });
    }
    if (init?.method === "POST") throw new Error("No replay or draft submission expected");
    if (url.includes("/html")) return Response.json({ ...page, html: "<p>Logout article.</p>", headings: [] });
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    return Response.json(url.includes("/tree") ? tree : page);
  }));
  const view = mount(signedIn, "/docs/note");
  let authority!: ReturnType<typeof useAdminReadLifetime>;
  function Authority() { authority = useAdminReadLifetime(); return null; }
  render(<QueryClientProvider client={view.client}><Authority /></QueryClientProvider>);
  await view.findByText("Logout article.");
  fireEvent.click(await view.findByRole("button", { name: "Start a discussion" }));
  const draft = await view.findByRole("textbox", { name: "Comment" });
  fireEvent.change(draft, { target: { value: "Retain this exact logout draft" } });
  await waitFor(() => expect(authority.ready).toBe(true));
  const epoch = authority.epoch;
  view.client.setQueryData(["admin", "tokens"], { tokens: ["private cached authority"] });
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  const alert = await view.findByRole("alert");
  expect(alert.textContent).toContain(message);
  expect(alert.textContent).not.toContain("Untrusted body");
  expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(signedIn);
  expect(view.getByRole("textbox", { name: "Comment" })).toBe(draft);
  expect(draft).toHaveProperty("value", "Retain this exact logout draft");
  expect(authority.ready).toBe(false);
  expect(authority.epoch).toBeGreaterThan(epoch);
  expect(view.client.getQueryData(["admin", "tokens"])).toBeUndefined();
  expect(view.getByRole("button", { name: "Retry session" })).toHaveProperty("disabled", false);
  expect(view.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false);
  expect(posts).toBe(1);
});

it("uses CSRF to sign out, keeps uncertain network outcomes visible and allows a confirmed retry", async () => {
  let attempts = 0;
  let authenticated = true;
  const tokens: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (String(input).endsWith("/session")) return Response.json(authenticated ? signedIn : signedOut);
    if (String(input).endsWith("/logout")) {
      tokens.push(new Headers(init?.headers).get("X-CSRF-Token") ?? "");
      if (++attempts === 1) throw new TypeError("offline");
      authenticated = false;
      return new Response(null, { status: 204 });
    }
    return Response.json(tree);
  }));
  const view = mount(signedIn);
  fireEvent.click(await view.findByRole("button", { name: "Sign out" }));
  expect((await view.findByRole("alert")).textContent).toContain("could not be confirmed");
  expect(view.getByRole("button", { name: "Sign out" })).toBeTruthy();
  expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(signedIn);
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  expect(await view.findByRole("form", { name: "Sign in" })).toBeTruthy();
  expect(view.getByRole("status").textContent).toMatch(/Loaded content and drafts remain visible on this device/);
  expect(tokens).toEqual(["fresh-token", "fresh-token"]);
  expect(await csrfToken()).toBeNull();
});

it.each(["off", "proxy"])("does not offer builtin password controls for %s mode", async (mode) => {
  vi.stubGlobal("fetch", vi.fn(async () => Response.json(tree)));
  const view = mount({ ...signedOut, auth_mode: mode });
  await waitFor(() => expect(view.container.querySelector("[data-pb-shell]")).toBeTruthy());
  expect(view.queryByLabelText("Password")).toBeNull();
  expect(view.queryByRole("button", { name: "Sign out" })).toBeNull();
  if (mode === "proxy") expect(view.getByText(/external authentication/)).toBeTruthy();
});

it("does not show a permanent account banner to authenticated proxy users", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => Response.json(tree)));
  const view = mount({ ...signedIn, auth_mode: "proxy" });
  await waitFor(() => expect(view.container.querySelector("[data-pb-shell]")).toBeTruthy());
  expect(view.queryByRole("region", { name: "Account" })).toBeNull();
});

it.each([403, 429])("marks a retained folder listing stale after %s and permits an explicit recovery", async (failure) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  let failing = true;
  vi.stubGlobal("fetch", vi.fn(async () => failing ?
    Response.json({ error: { code: "read_refused", message: "Read refused" } }, { status: failure }) : Response.json(tree)));
  const view = mount(signedIn);
  await waitFor(() => expect(view.container.querySelector("[data-pb-folder]")).toBeTruthy());
  await act(async () => { await view.client.refetchQueries({ queryKey: treeQuery.queryKey }); });
  expect(view.client.getQueryState(treeQuery.queryKey)?.status).toBe("error");
  expect(view.container.querySelector("[data-pb-folder]")).toBeTruthy();
  expect(view.getByRole("alert").textContent).toMatch(/Showing an earlier copy/);
  if (failure === 403) expect(view.getByRole("alert").textContent).toContain("Access to this folder listing was denied");
  failing = false;
  fireEvent.click(view.getByRole("button", { name: "Retry folder listing" }));
  await waitFor(() => expect(view.queryByRole("alert")).toBeNull());
  expect(view.container.querySelector("[data-pb-folder]")).toBeTruthy();
});

it("keeps the direct React root on the same URL after sign-in and exposes an explicit workspace link", async () => {
  let authenticated = false;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    if (String(input).endsWith("/session")) return Response.json(authenticated ? signedIn : signedOut);
    if (String(input).endsWith("/login")) { authenticated = true; return Response.json({ csrf_token: "fresh-token" }); }
    return authenticated ? Response.json(tree) : Response.json({ error: { code: "unauthorized", message: "Sign in" } }, { status: 401 });
  }));
  const view = mount(signedOut, "/");
  await view.findByRole("form", { name: "Sign in" });
  fireEvent.change(view.getByLabelText("Username"), { target: { value: "reader" } });
  fireEvent.change(view.getByLabelText("Password"), { target: { value: "correct-password" } });
  fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
  expect((await view.findByRole("link", { name: "Open workspace" })).getAttribute("href")).toBe("/docs");
  expect(view.history.location.href).toBe("/");
});

it("renders the sign-in form at the unauthenticated root without awaiting the protected tree", async () => {
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => String(input).endsWith("/session") ? Response.json(signedOut) :
    Response.json({ error: { code: "unauthorized", message: "Sign in" } }, { status: 401 })));
  const view = mount(signedOut, "/");
  view.client.removeQueries({ queryKey: treeQuery.queryKey });
  expect(await view.findByRole("form", { name: "Sign in" })).toBeTruthy();
  expect(view.history.location.href).toBe("/");
});

it.each([false, true])("retries anonymous proxy verification without replacing its draft (failure first: %s)", async (failFirst) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  const anonymous = { ...signedOut, auth_mode: "proxy" };
  const verified = { ...signedIn, auth_mode: "proxy" };
  const page = { id: "01970000-0000-7000-8000-00000000fa05", root: "docs", path: "note.md", url: "/docs/note",
    title: "Note", markdown: "Proxy authored content.", frontmatter: {}, content_hash: "sha256:proxy", id_materialized: true, commit: null };
  let release!: (response: Response) => void;
  const held = new Promise<Response>((done) => { release = done; });
  let sessionReads = 0;
  const writes: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (init?.method === "POST" || init?.method === "PUT") { writes.push(url); throw new Error("Unexpected mutation"); }
    if (url.endsWith("/session")) {
      sessionReads++;
      if (sessionReads === 1) return held;
      return Response.json(anonymous);
    }
    if (url.includes("/tree")) return Response.json(tree);
    if (url.includes("/html")) return Response.json({ ...page, html: "<p>Proxy authored content.</p>", headings: [] });
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    return Response.json(page);
  }));
  const view = mount(anonymous, "/docs/note");
  await view.findByText("Proxy authored content.");
  const article = view.container.querySelector("[data-pb-page-article]");
  fireEvent.click(await view.findByRole("button", { name: "Start a discussion" }));
  const draft = await view.findByRole("textbox", { name: "Comment" });
  fireEvent.change(draft, { target: { value: "Keep proxy draft" } });
  try {
    const retry = view.getByRole("button", { name: "Retry session" });
    fireEvent.click(retry);
    await waitFor(() => expect(sessionReads).toBe(1));
    expect(retry.isConnected).toBe(true);
    expect(view.getByRole("button", { name: "Retry session" })).toBe(retry);
    expect(view.queryByText(/Your cached session could not be verified/)).toBeNull();
    await waitFor(() => expect(retry).toHaveProperty("disabled", true));
    expect(view.getByRole("textbox", { name: "Comment" })).toBe(draft);
    expect(draft).toHaveProperty("value", "Keep proxy draft");
    expect(view.history.location.href).toBe("/docs/note");
    expect(writes).toEqual([]);
  } finally {
    await act(async () => { release(failFirst ? new Response(null, { status: 503 }) : Response.json(verified)); });
  }
  if (failFirst) {
    await view.findByText(/Your cached session could not be verified/);
    expect(view.getAllByRole("button", { name: "Retry session" })).toHaveLength(1);
    fireEvent.click(view.getByRole("button", { name: "Retry session" }));
    await waitFor(() => expect(sessionReads).toBe(2));
    await waitFor(() => expect(view.client.getQueryState(sessionQuery.queryKey)?.fetchStatus).toBe("idle"));
    expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(anonymous);
    expect(view.getByText(/external authentication/)).toBeTruthy();
    expect(view.getAllByRole("button", { name: "Retry session" })).toHaveLength(1);
    expect(view.queryByRole("alert")).toBeNull();
  } else {
    await waitFor(() => expect(view.queryByRole("region", { name: "Account" })).toBeNull());
    expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(verified);
  }
  expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
  expect(view.getByRole("textbox", { name: "Comment" })).toBe(draft);
  expect(draft).toHaveProperty("value", "Keep proxy draft");
  expect(view.history.location.href).toBe("/docs/note");
  expect(writes).toEqual([]);
});

it.each(["login", "logout"])("reports a second control's local %s refusal while the first real login owns the transition", async (action) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  const page = { id: "01970000-0000-7000-8000-00000000fa06", root: "docs", path: "note.md", url: "/docs/note",
    title: "Note", markdown: "Overlapping control source.", frontmatter: {}, content_hash: "sha256:controls", id_materialized: true, commit: null };
  let release!: (response: Response) => void;
  const held = new Promise<Response>((done) => { release = done; });
  let firstSettled = false;
  const mutations: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (init?.method === "POST" || init?.method === "PUT") {
      mutations.push(url);
      if (url.endsWith("/login") && mutations.length === 1) { const response = await held; firstSettled = true; return response; }
      throw new Error("Second mutation must be locally refused");
    }
    if (url.endsWith("/session")) return Response.json(signedIn);
    if (url.includes("/tree")) return Response.json(tree);
    if (url.includes("/html")) return Response.json({ ...page, html: "<p>Overlapping control source.</p>", headings: [] });
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    return Response.json(page);
  }));
  const first = mount(signedOut, "/docs/note");
  const second = mount(action === "login" ? signedOut : signedIn, "/docs/note");
  const one = within(first.container); const two = within(second.container);
  const drafts: HTMLElement[] = [];
  try {
    for (const control of [one, two]) {
      await control.findByText("Overlapping control source.");
      fireEvent.click(await control.findByRole("button", { name: "Start a discussion" }));
      const draft = await control.findByRole("textbox", { name: "Comment" });
      fireEvent.change(draft, { target: { value: "Keep each control draft" } }); drafts.push(draft);
    }
    fireEvent.change(one.getByLabelText("Username"), { target: { value: "reader" } });
    fireEvent.change(one.getByLabelText("Password"), { target: { value: "correct-password" } });
    fireEvent.submit(one.getByRole("form", { name: "Sign in" }));
    await waitFor(() => expect(mutations).toEqual(["/api/v1/login"]));
    expect(one.getByRole("button", { name: "Signing in…" })).toHaveProperty("disabled", true);
    if (action === "login") {
      fireEvent.change(two.getByLabelText("Username"), { target: { value: "reader" } });
      fireEvent.change(two.getByLabelText("Password"), { target: { value: "correct-password" } });
      expect(two.getByRole("button", { name: "Sign in" })).toHaveProperty("disabled", false);
      fireEvent.submit(two.getByRole("form", { name: "Sign in" }));
    } else {
      expect(two.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false);
      fireEvent.click(two.getByRole("button", { name: "Sign out" }));
    }
    expect((await two.findByRole("alert")).textContent).toContain("Sign-in state changed or is being updated. Check the action's outcome before trying again.");
    expect(mutations).toEqual(["/api/v1/login"]); expect(firstSettled).toBe(false);
    // A subsequent actual mutation still refuses: the second control did not release the first owner's transition.
    await expect(withCsrf(async () => { throw new Error("must not send"); })).rejects.toBeInstanceOf(MutationSessionChangedError);
    for (const [index, control] of [one, two].entries()) {
      expect(control.getByRole("textbox", { name: "Comment" })).toBe(drafts[index]);
      expect(drafts[index]).toHaveProperty("value", "Keep each control draft");
    }
  } finally {
    await act(async () => { release(Response.json({ csrf_token: "fresh-token" })); });
    await one.findByText("Signed in. Your open drafts are still here.");
    await waitFor(() => expect(one.queryByRole("button", { name: "Signing in…" })).toBeNull());
    first.unmount(); second.unmount(); first.client.clear(); second.client.clear();
  }
  expect(firstSettled).toBe(true);
});

it.each([
  [401, "Check your username or password and try again."],
  [429, "Too many sign-in attempts. Wait a moment and try again."],
  [404, "Sign-in could not be confirmed. Check your connection and try again."],
  [400, "The server refused the sign-in request. Retry session to check access."],
  [403, "The server refused the sign-in request. Retry session to check access."],
  [415, "The server refused the sign-in request. Retry session to check access."],
  [421, "Sign-in was refused for this connection. Retry session to check access."],
  [500, "The server could not confirm sign-in. Retry session to check access."],
  [503, "The server could not confirm sign-in. Retry session to check access."],
])("uses safe fixed sign-in feedback for HTTP %s", async (status, message) => {
  const hostile = "<script>raw-server-detail password=correct-password token=private-token</script>";
  let posts = 0;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (String(input).endsWith("/login")) {
      expect(init?.method).toBe("POST"); posts++;
      return Response.json({ error: { code: "hostile", message: hostile } }, { status: Number(status) });
    }
    return Response.json(String(input).endsWith("/session") ? signedOut : tree);
  }));
  const view = mount(); const control = within(view.container);
  try {
    await control.findByRole("form", { name: "Sign in" });
    enterSignIn(control);
    const alert = await control.findByRole("alert");
    expect(alert.firstChild?.textContent).toBe(message);
    expect(control.getByLabelText("Password")).toHaveProperty("value", "");
    expect(control.getByLabelText("Username")).toHaveProperty("value", "reader");
    expect(control.getByRole("button", { name: "Sign in" })).toHaveProperty("disabled", false);
    expect(view.container.textContent).not.toContain(hostile);
    expect(view.container.textContent).not.toMatch(/raw-server-detail|correct-password|private-token/);
    expect(posts).toBe(1);
  } finally { view.unmount(); view.client.clear(); }
});

it("keeps accepted sign-in uncertain when verification returns 503", async () => {
  let posts = 0; let reads = 0;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    if (String(input).endsWith("/login")) { posts++; return Response.json({}); }
    if (String(input).endsWith("/session")) { reads++; return Response.json({ error: { message: "raw-private-detail" } }, { status: 503 }); }
    return Response.json(tree);
  }));
  const view = mount(); const control = within(view.container);
  try {
    await control.findByRole("form", { name: "Sign in" }); enterSignIn(control);
    expect((await control.findByRole("alert")).firstChild?.textContent).toBe("Sign-in was accepted, but your signed-in session could not be confirmed. Retry session to check access.");
    expect(control.getByLabelText("Password")).toHaveProperty("value", "");
    expect(control.getByLabelText("Username")).toHaveProperty("value", "reader");
    expect(view.container.textContent).not.toContain("raw-private-detail"); expect(posts).toBe(1); expect(reads).toBe(1);
  } finally { view.unmount(); view.client.clear(); }
});

it("retains the ordinary sign-in network uncertainty message", async () => {
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    if (String(input).endsWith("/login")) throw new TypeError("offline");
    return Response.json(tree);
  }));
  const view = mount();
  await view.findByRole("form", { name: "Sign in" });
  fireEvent.change(view.getByLabelText("Username"), { target: { value: "reader" } });
  fireEvent.change(view.getByLabelText("Password"), { target: { value: "correct-password" } });
  fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
  expect((await view.findByRole("alert")).textContent).toContain("Sign-in could not be confirmed. Check your connection and try again.");
});

it("retains the ordinary proxy retry through authenticated publication and held ancillary recovery", async () => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  const anonymous = { ...signedOut, auth_mode: "proxy" }; const verified = { ...signedIn, auth_mode: "proxy" };
  let releaseSession!: (response: Response) => void; let releaseTree!: (response: Response) => void;
  const sessionHeld = new Promise<Response>((done) => { releaseSession = done; });
  const treeHeld = new Promise<Response>((done) => { releaseTree = done; });
  let failingTree = false; let recoveringTree = false; let recoveryStarted = false; let sessionReads = 0;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST" || init?.method === "PUT") throw new Error("No mutation expected");
    if (String(input).endsWith("/session")) { sessionReads++; return sessionHeld; }
    if (recoveringTree) { recoveryStarted = true; return treeHeld; }
    return failingTree ? new Response(null, { status: 503 }) : Response.json(tree);
  }));
  const view = mount(anonymous);
  await view.findByText(/external authentication/);
  failingTree = true;
  await act(async () => { await view.client.refetchQueries({ queryKey: treeQuery.queryKey }); });
  recoveringTree = true;
  const retry = view.getByRole("button", { name: "Retry session" });
  try {
    fireEvent.click(retry);
    await waitFor(() => expect(sessionReads).toBe(1));
    expect(retry.isConnected).toBe(true); expect(retry).toHaveProperty("disabled", true);
    await act(async () => releaseSession(Response.json(verified)));
    await waitFor(() => expect(recoveryStarted).toBe(true));
    expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(verified);
    expect(view.getByRole("button", { name: "Retry session" })).toBe(retry);
    expect(retry.isConnected).toBe(true); expect(retry).toHaveProperty("disabled", true);
    expect(view.queryByText(/Your cached session could not be verified/)).toBeNull();
  } finally {
    await act(async () => { releaseSession(Response.json(verified)); releaseTree(Response.json(tree)); });
  }
  await waitFor(() => expect(view.queryByRole("region", { name: "Account" })).toBeNull());
  expect(view.history.location.href).toBe("/docs"); expect(sessionReads).toBe(1);
});

it("keeps local proxy progress active after a superseded refresh settles while another invocation is held", async () => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  const anonymous = { ...signedOut, auth_mode: "proxy" };
  let releaseFirst!: (value: SessionResponse) => void; let releaseSecond!: (value: Response) => void;
  const firstBody = new Promise<SessionResponse>((done) => { releaseFirst = done; });
  const secondResponse = new Promise<Response>((done) => { releaseSecond = done; });
  let sessionReads = 0; let firstSignal: AbortSignal | undefined;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (String(input).endsWith("/session")) {
      if (++sessionReads === 1) {
        firstSignal = init?.signal as AbortSignal;
        const response = Response.json(anonymous); vi.spyOn(response, "json").mockReturnValue(firstBody); return response;
      }
      return secondResponse;
    }
    return Response.json(tree);
  }));
  const view = mount(anonymous);
  const retry = await view.findByRole("button", { name: "Retry session" });
  const invoke = Object.entries(retry).find(([key]) => key.startsWith("__reactProps$"))![1].onClick as () => void;
  try {
    fireEvent.click(retry);
    await waitFor(() => expect(sessionReads).toBe(1));
    await act(async () => invoke());
    await waitFor(() => expect(sessionReads).toBe(2));
    expect(firstSignal?.aborted).toBe(true);
    expect(view.getByRole("button", { name: "Retry session" })).toBe(retry);
    expect(retry.isConnected).toBe(true); expect(retry).toHaveProperty("disabled", true);
    expect(view.queryByText(/Your cached session could not be verified/)).toBeNull();
    await act(async () => releaseFirst(anonymous));
    expect(retry.isConnected).toBe(true); expect(retry).toHaveProperty("disabled", true);
    expect(view.queryByText(/Your cached session could not be verified/)).toBeNull();
  } finally {
    await act(async () => { releaseFirst(anonymous); releaseSecond(Response.json(anonymous)); });
  }
  await waitFor(() => expect(retry).toHaveProperty("disabled", false));
  expect(view.getByRole("button", { name: "Retry session" })).toBe(retry);
  expect(retry.isConnected).toBe(true); expect(view.queryByRole("alert")).toBeNull();
  expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(anonymous); expect(sessionReads).toBe(2);
});

const logoutTimeout = "Sign-out timed out. It may have completed. Retry session to check access.";
const verificationTimeout = "Session verification or refresh timed out. Retry session to check access.";
function enterSignIn(control: ReturnType<typeof within>) {
  fireEvent.change(control.getByLabelText("Username"), { target: { value: "reader" } });
  fireEvent.change(control.getByLabelText("Password"), { target: { value: "secret" } });
  fireEvent.submit(control.getByRole("form", { name: "Sign in" }));
}

it.each(["login body", "logout session", "logout post", "logout refresh", "verification response", "verification body", "ancillary"])(
  "one real auth operation bounds its held %s and requires explicit recovery", async (stage) => {
    const logout = stage.startsWith("logout"); const held = deferred<Response>(); const body = deferred<unknown>();
    let blocked = false; let healthy = false; let failingTree = false; let signal: AbortSignal | undefined;
    let posts = 0; let sessionReads = 0;
    const failed = () => Response.json({ error: { code: "csrf_failed" } }, { status: 403 });
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/login")) {
        posts++;
        if (stage === "login body" && !healthy) {
          signal = init?.signal as AbortSignal; blocked = true;
          const response = new Response(null, { status: 401 }); vi.spyOn(response, "json").mockReturnValue(body.promise); return response;
        }
        return Response.json({});
      }
      if (url.endsWith("/logout")) {
        posts++;
        if (stage === "logout post" && !healthy) { signal = init?.signal as AbortSignal; blocked = true; return held.promise; }
        return stage === "logout refresh" && !healthy ? failed() : new Response(null, { status: 204 });
      }
      if (url.endsWith("/session")) {
        sessionReads++;
        if (!healthy && (stage === "logout session" || stage === "logout refresh" && sessionReads === 2 || stage.startsWith("verification"))) {
          signal = init?.signal as AbortSignal; blocked = true;
          if (stage === "verification body") { const response = Response.json(signedIn); vi.spyOn(response, "json").mockReturnValue(body.promise); return response; }
          return held.promise;
        }
        return Response.json(signedIn);
      }
      if (stage === "ancillary" && failingTree) {
        if (posts > 0 && !healthy) { signal = init?.signal as AbortSignal; blocked = true; return held.promise; }
        if (!healthy) return new Response(null, { status: 503 });
      }
      return Response.json(tree);
    }));
    const view = mount(logout ? signedIn : signedOut);
    const control = within(view.container);
    await control.findByRole("button", { name: logout ? "Sign out" : "Sign in" });
    if (stage === "ancillary") {
      failingTree = true;
      await act(async () => { await view.client.refetchQueries({ queryKey: treeQuery.queryKey }); });
    }
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    try {
      if (logout) fireEvent.click(control.getByRole("button", { name: "Sign out" })); else enterSignIn(control);
      await tick(); expect(blocked).toBe(true);
      await tick(29_999);
      const send = vi.fn(async () => new Response(null, { status: 204 }));
      await expect(withCsrf(send)).rejects.toBeInstanceOf(MutationSessionChangedError); expect(send).not.toHaveBeenCalled();
      await tick(1);
      expect(control.getByRole("region", { name: "Account" }).textContent).toContain(logout ? logoutTimeout : loginTimeout);
      expect(signal?.aborted).toBe(true);
      expect(control.getByRole("button", { name: "Retry session" })).toHaveProperty("disabled", false);
      if (!logout && control.queryByLabelText("Password")) expect(control.getByLabelText("Password")).toHaveProperty("value", "");
      const postCount = posts; healthy = true;
      fireEvent.click(control.getByRole("button", { name: "Retry session" })); await tick();
      expect(control.queryByText(logout ? logoutTimeout : loginTimeout)).toBeNull();
      expect(posts).toBe(postCount);
      await act(async () => { held.resolve(Response.json(signedIn)); body.resolve(signedIn); }); await tick();
      expect(control.queryByText(/Signed out\. Loaded/)).toBeNull();
      expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(signedIn);
    } finally {
      await act(async () => { held.resolve(Response.json(signedIn)); body.resolve(signedIn); });
      view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers();
    }
  },
);

it("spends 20 seconds on login and only 10 more on verification under the same budget", async () => {
  const login = deferred<Response>(); const verification = deferred<Response>(); let verifying = false;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    if (String(input).endsWith("/login")) return login.promise;
    if (String(input).endsWith("/session")) { verifying = true; return verification.promise; }
    return Response.json(tree);
  }));
  const view = mount(); const control = within(view.container); await control.findByRole("form", { name: "Sign in" });
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    enterSignIn(control); await tick(20_000);
    await act(async () => login.resolve(Response.json({}))); await tick(); expect(verifying).toBe(true);
    await tick(9_999); expect(control.queryByRole("alert")).toBeNull();
    await tick(1); expect(control.getByRole("alert").textContent).toContain(loginTimeout);
  } finally {
    await act(async () => { login.resolve(Response.json({})); verification.resolve(Response.json(signedIn)); });
    view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers();
  }
});

it.each(["anonymous proxy", "authenticated proxy ancillary", "builtin", "no data"])("shows bounded explicit verification feedback for %s", async (kind) => {
  const proxy = kind.includes("proxy"); const anonymous = { ...signedOut, auth_mode: proxy ? "proxy" : "builtin" };
  const verified = { ...signedIn, auth_mode: proxy ? "proxy" : "builtin" };
  const held = deferred<Response>(); let hold = false; let healthy = false; let blocked = false; let ancillary = false;
  let signal: AbortSignal | undefined; let posts = 0; let authority = { ready: false, epoch: 0 };
  function Authority() { authority = useAdminReadLifetime(); return null; }
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") posts++;
    if (String(input).endsWith("/session")) {
      if (kind === "no data" && !hold) return new Response(null, { status: 503 });
      if (hold && !healthy && kind !== "authenticated proxy ancillary") { blocked = true; signal = init?.signal as AbortSignal; return held.promise; }
      return Response.json(verified);
    }
    if (ancillary && !healthy) {
      if (hold) { blocked = true; signal = init?.signal as AbortSignal; return held.promise; }
      return new Response(null, { status: 503 });
    }
    return Response.json(tree);
  }));
  const view = mount(anonymous, "/docs", (client) => { if (kind === "no data") client.removeQueries({ queryKey: sessionQuery.queryKey }); });
  const control = within(view.container);
  if (kind === "no data") {
    await control.findByText(/Could not check sign-in/);
  } else if (kind === "builtin") {
    await control.findByRole("form", { name: "Sign in" });
    // Publish an actual failed read to expose builtin Retry without any mutation.
    vi.mocked(fetch).mockImplementationOnce(async () => new Response(null, { status: 503 }));
    await act(async () => { await view.client.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  } else await control.findByText(/external authentication/);
  const observer = render(<QueryClientProvider client={view.client}><Authority /></QueryClientProvider>);
  if (kind === "authenticated proxy ancillary") {
    ancillary = true; await act(async () => { await view.client.refetchQueries({ queryKey: treeQuery.queryKey }); });
  }
  const retry = control.getByRole("button", { name: "Retry session" });
  hold = true;
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    fireEvent.click(retry); await tick(); expect(blocked).toBe(true);
    if (proxy) { expect(retry.isConnected).toBe(true); expect(retry).toHaveProperty("disabled", true); }
    if (kind === "authenticated proxy ancillary") expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(verified);
    await tick(30_000);
    expect(control.getByRole("region", { name: "Account" }).textContent).toContain(verificationTimeout);
    expect(control.getByRole("button", { name: "Retry session" })).toHaveProperty("disabled", false);
    expect(signal?.aborted).toBe(true); expect(authority.ready).toBe(false);
    healthy = true;
    fireEvent.click(control.getByRole("button", { name: "Retry session" })); await tick();
    expect(control.queryByText(verificationTimeout)).toBeNull(); expect(authority.ready).toBe(true);
    expect(posts).toBe(0);
  } finally {
    await act(async () => held.resolve(Response.json(verified)));
    observer.unmount(); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers();
  }
});

it.each(["login", "logout"])("a late timed-out %s cannot clear a newer login's input or transition", async (kind) => {
  const old = deferred<Response>(); const newer = deferred<Response>(); let posts = 0;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") { posts++; return posts === 1 ? old.promise : newer.promise; }
    return Response.json(String(input).endsWith("/session") ? signedOut : tree);
  }));
  const view = mount(kind === "login" ? signedOut : signedIn); const control = within(view.container);
  await control.findByRole("button", { name: kind === "login" ? "Sign in" : "Sign out" });
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    if (kind === "login") enterSignIn(control); else fireEvent.click(control.getByRole("button", { name: "Sign out" }));
    await tick(); await tick(30_000);
    fireEvent.click(control.getByRole("button", { name: "Retry session" })); await tick();
    enterSignIn(control);
    fireEvent.change(control.getByLabelText("Username"), { target: { value: "newer" } });
    await act(async () => old.resolve(kind === "logout" ? new Response(null, { status: 204 }) : Response.json({})));
    await tick();
    expect(control.getByRole("button", { name: "Signing in…" })).toHaveProperty("disabled", true);
    expect(control.getByLabelText("Username")).toHaveProperty("value", "newer");
    expect(control.getByLabelText("Password")).toHaveProperty("value", "secret");
    expect(control.getByRole("status").textContent).toBe("");
    const send = vi.fn(async () => new Response(null, { status: 204 }));
    await expect(withCsrf(send)).rejects.toBeInstanceOf(MutationSessionChangedError); expect(send).not.toHaveBeenCalled();
    expect(posts).toBe(2);
  } finally {
    await act(async () => { old.resolve(Response.json({})); newer.resolve(Response.json({})); });
    view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers();
  }
});

const retainedClick = (button: HTMLElement) => Object.entries(button).find(([key]) => key.startsWith("__reactProps$"))![1].onClick as () => void;

it("unmount cancels held login and retained callbacks cannot affect a new control on the same client", async () => {
  const old = deferred<Response>(); const newer = deferred<Response>(); let posts = 0; let oldSignal: AbortSignal | undefined;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (String(input).endsWith("/login")) { posts++; if (posts === 1) { oldSignal = init?.signal as AbortSignal; return old.promise; } return newer.promise; }
    return Response.json(signedOut);
  }));
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } }); client.setQueryData(sessionQuery.queryKey, signedOut);
  const one = render(<QueryClientProvider client={client}><AuthControls /></QueryClientProvider>);
  enterSignIn(within(one.container)); await waitFor(() => expect(posts).toBe(1));
  const form = within(one.container).getByRole("form", { name: "Sign in" });
  const submit = Object.entries(form).find(([key]) => key.startsWith("__reactProps$"))![1].onSubmit as (event: { preventDefault: () => void }) => void;
  one.unmount(); expect(oldSignal?.aborted).toBe(true);
  const two = render(<QueryClientProvider client={client}><AuthControls /></QueryClientProvider>);
  try {
    enterSignIn(within(two.container)); await waitFor(() => expect(posts).toBe(2));
    await act(async () => { submit({ preventDefault() {} }); old.resolve(Response.json({})); });
    expect(posts).toBe(2);
    expect(within(two.container).getByRole("button", { name: "Signing in…" })).toHaveProperty("disabled", true);
    await expect(withCsrf(async () => { throw new Error("must not send"); })).rejects.toBeInstanceOf(MutationSessionChangedError);
  } finally {
    await act(async () => { old.resolve(Response.json({})); newer.resolve(Response.json({})); });
    two.unmount(); client.clear();
  }
});

it("an older control's deadline cannot retire a newer verified epoch on their shared QueryClient", async () => {
  const held = deferred<Response>(); let recovering = false; let started = false; let reads = 0;
  let authority = { ready: false, epoch: 0 };
  function Authority() { authority = useAdminReadLifetime(); return null; }
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    if (String(input).endsWith("/session")) { reads++; return Response.json({ ...signedIn, auth_mode: "proxy" }); }
    if (recovering) { started = true; return held.promise; }
    return new Response(null, { status: 503 });
  }));
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(sessionQuery.queryKey, { ...signedOut, auth_mode: "proxy" });
  client.setQueryData(["recovery"], { old: true });
  // This existing kind of read does not consume AbortSignal. Detaching its observer retains its pending fetch.
  const observer = new QueryObserver(client, { queryKey: ["recovery"], queryFn: () => getJson("/recovery"), staleTime: Infinity });
  const unsubscribe = observer.subscribe(() => {});
  await client.refetchQueries({ queryKey: ["recovery"] }); recovering = true;
  const one = render(<QueryClientProvider client={client}><AuthControls /></QueryClientProvider>);
  const two = render(<QueryClientProvider client={client}><AuthControls /><Authority /></QueryClientProvider>);
  const first = within(one.container); const second = within(two.container);
  const invokeSecond = retainedClick(second.getByRole("button", { name: "Retry session" }));
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    fireEvent.click(first.getByRole("button", { name: "Retry session" })); await tick(); expect(started).toBe(true);
    unsubscribe();
    await act(async () => invokeSecond()); await tick();
    expect(authority.ready).toBe(true); const epoch = authority.epoch;
    await tick(30_000);
    expect(authority.ready).toBe(true); expect(authority.epoch).toBe(epoch);
    expect(first.queryByRole("alert")).toBeNull(); expect(first.queryByRole("region", { name: "Account" })).toBeNull();
    await act(async () => held.resolve(Response.json({ old: false }))); await tick();
    expect(authority.ready).toBe(true); expect(reads).toBe(2);
  } finally {
    unsubscribe(); await act(async () => held.resolve(Response.json({ old: false })));
    one.unmount(); two.unmount(); client.clear(); vi.clearAllTimers(); vi.useRealTimers();
  }
});

it("deadline cleanup cancels only the query/promise pairs it started", async () => {
  const old = deferred<Response>(); const other = deferred<Response>(); const newer = deferred<Response>();
  let recovering = false; let firstReads = 0; let newSignal: AbortSignal | undefined;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json({ ...signedIn, auth_mode: "proxy" });
    if (!recovering) return new Response(null, { status: 503 });
    if (url === "/first") { if (++firstReads === 1) return old.promise; newSignal = init?.signal as AbortSignal; return newer.promise; }
    return other.promise;
  }));
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(sessionQuery.queryKey, { ...signedOut, auth_mode: "proxy" });
  const stops = ["first", "other"].map((name) => {
    client.setQueryData([name], { old: true });
    return new QueryObserver(client, { queryKey: [name], queryFn: ({ signal }) => getJson(`/${name}`, signal), staleTime: Infinity }).subscribe(() => {});
  });
  await client.refetchQueries({ predicate: (query) => query.queryKey[0] !== "session" }); recovering = true;
  const view = render(<QueryClientProvider client={client}><AuthControls /></QueryClientProvider>); const control = within(view.container);
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  let fresh: Promise<void> | undefined;
  try {
    fireEvent.click(control.getByRole("button", { name: "Retry session" })); await tick(); expect(firstReads).toBe(1);
    fresh = client.refetchQueries({ queryKey: ["first"] }); await tick(); expect(firstReads).toBe(2);
    await tick(30_000);
    expect(control.getByRole("alert").textContent).toContain(verificationTimeout);
    expect(newSignal?.aborted).toBe(false);
    expect(client.getQueryState(["first"])?.fetchStatus).toBe("fetching");
    await act(async () => newer.resolve(Response.json({ fresh: true }))); await fresh;
    expect(client.getQueryData(["first"])).toEqual({ fresh: true });
  } finally {
    await act(async () => { old.resolve(Response.json({ stale: true })); other.resolve(Response.json({})); newer.resolve(Response.json({ fresh: true })); });
    await fresh; stops.forEach((stop) => stop()); view.unmount(); client.clear(); vi.clearAllTimers(); vi.useRealTimers();
  }
});

it.each(["discussion", "editor"])("retains the exact %s draft through auth uncertainty and fresh recovery", async (kind) => {
  const held = deferred<Response>();
  const page = { id: "01970000-0000-7000-8000-00000000fab1", root: "docs", path: "note.md", url: "/docs/note", title: "Note",
    markdown: "Retained document.", frontmatter: {}, content_hash: "sha256:retained", id_materialized: true, commit: null };
  let authority = { ready: false, epoch: 0 };
  function Authority() { authority = useAdminReadLifetime(); return null; }
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/logout")) return held.promise;
    if (url.endsWith("/session")) return Response.json(signedIn);
    if (url.endsWith("/tree")) return Response.json(tree);
    if (url.endsWith("/preview")) return Response.json({ html: "", headings: [] });
    if (url.includes("/html")) return Response.json({ ...page, html: "<p>Retained document.</p>", headings: [] });
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    return Response.json(page);
  }));
  const view = mount(signedIn, kind === "editor" ? "/docs/note?mode=edit" : "/docs/note");
  const control = within(view.container); let draft: HTMLElement; let editor: EditorView | undefined;
  if (kind === "editor") {
    draft = await waitFor(() => { const node = view.container.querySelector<HTMLElement>(".cm-editor"); expect(node).toBeTruthy(); return node!; });
    editor = EditorView.findFromDOM(draft)!;
    await act(async () => editor!.dispatch({ changes: { from: 0, insert: "Keep exact timeout draft. " } }));
  } else {
    fireEvent.click(await control.findByRole("button", { name: "Start a discussion" }));
    draft = control.getByRole("textbox", { name: "Comment" }); fireEvent.change(draft, { target: { value: "Keep exact timeout draft." } });
  }
  const observer = render(<QueryClientProvider client={view.client}><Authority /></QueryClientProvider>);
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    fireEvent.click(control.getByRole("button", { name: "Sign out" })); await tick(); await tick(30_000);
    expect(control.getByRole("region", { name: "Account" }).textContent).toContain(logoutTimeout);
    expect(authority.ready).toBe(false);
    const assertDraft = () => {
      if (editor) { expect(view.container.querySelector(".cm-editor")).toBe(draft); expect(EditorView.findFromDOM(draft)).toBe(editor); expect(editor.state.doc.toString()).toContain("Keep exact timeout draft."); }
      else { expect(control.getByRole("textbox", { name: "Comment" })).toBe(draft); expect(draft).toHaveProperty("value", "Keep exact timeout draft."); }
    };
    assertDraft(); fireEvent.click(control.getByRole("button", { name: "Retry session" })); await tick();
    expect(authority.ready).toBe(true); assertDraft();
  } finally {
    await act(async () => held.resolve(new Response(null, { status: 204 })));
    observer.unmount(); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers();
  }
});

it("confirmed logout retains the genuine same-session CSRF retry", async () => {
  let reads = 0; const tokens: (string | null)[] = [];
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (String(input).endsWith("/session")) { reads++; return Response.json(signedIn); }
    if (String(input).endsWith("/logout")) {
      tokens.push(new Headers(init?.headers).get("X-CSRF-Token"));
      return tokens.length === 1 ? Response.json({ error: { code: "csrf_failed" } }, { status: 403 }) : new Response(null, { status: 204 });
    }
    return Response.json(tree);
  }));
  const view = mount(signedIn); const control = within(view.container);
  try {
    fireEvent.click(await control.findByRole("button", { name: "Sign out" }));
    await control.findByRole("form", { name: "Sign in" });
    expect(tokens).toEqual(["fresh-token", "fresh-token"]); expect(reads).toBe(2);
  } finally { view.unmount(); view.client.clear(); }
});

it.each([true, false])("checks the owned deadline after the held logout classification clone (expired: %s)", async (expired) => {
  const body = deferred<{ error: { code: string } }>();
  const refusal = Response.json({ error: { code: "csrf_failed" } }, { status: 403 });
  const clone = refusal.clone();
  const originalJson = vi.spyOn(refusal, "json");
  const cloneJson = vi.spyOn(clone, "json").mockReturnValue(body.promise);
  const cloneRead = vi.spyOn(refusal, "clone").mockReturnValue(clone);
  let reads = 0; let posts = 0;
  const tokens: (string | null)[] = [];
  let authority = { ready: false }; function Authority() { authority = useAdminReadLifetime(); return null; }
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (String(input).endsWith("/session")) { reads++; return Response.json(signedIn); }
    if (String(input).endsWith("/logout")) {
      posts++; tokens.push(new Headers(init?.headers).get("X-CSRF-Token"));
      return posts === 1 ? refusal : new Response(null, { status: 204 });
    }
    return Response.json(tree);
  }));
  const view = mount(signedIn); const control = within(view.container);
  const authorityView = render(<QueryClientProvider client={view.client}><Authority /></QueryClientProvider>);
  await control.findByRole("button", { name: "Sign out" });
  const initialReads = reads;
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  const clock = vi.spyOn(performance, "now");
  try {
    expect(initialReads).toBe(0);
    fireEvent.click(control.getByRole("button", { name: "Sign out" })); await tick();
    expect(cloneRead).toHaveBeenCalledTimes(1); expect(cloneJson).toHaveBeenCalledTimes(1);
    expect(originalJson).not.toHaveBeenCalled(); expect(posts).toBe(1);
    const heldReads = reads; expect(heldReads - initialReads).toBe(1);
    clock.mockReturnValue(expired ? 30_001 : 29_999);
    await act(async () => body.resolve({ error: { code: "csrf_failed" } }));
    // No scheduled timeout has fired; only the owned monotonic checkpoint can stop refresh/replay.
    expect(reads - heldReads).toBe(expired ? 0 : 1);
    expect(posts).toBe(expired ? 1 : 2); expect(originalJson).not.toHaveBeenCalled();
    if (expired) {
      expect(control.getByRole("alert").firstChild?.textContent).toBe(logoutTimeout);
      expect(control.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false);
      expect(control.getByRole("button", { name: "Retry session" })).toHaveProperty("disabled", false);
      expect(authority.ready).toBe(false);
      await act(async () => view.client.setQueryData(sessionQuery.queryKey, signedOut)); await tick();
      fireEvent.change(control.getByLabelText("Username"), { target: { value: "newer-user" } });
      fireEvent.change(control.getByLabelText("Password"), { target: { value: "newer-password" } });
      clock.mockReturnValue(0); await tick();
      expect(control.getByRole("alert").firstChild?.textContent).toBe(logoutTimeout);
      expect(control.getByLabelText("Username")).toHaveProperty("value", "newer-user");
      expect(control.getByLabelText("Password")).toHaveProperty("value", "newer-password");
      expect(reads).toBe(heldReads); expect(posts).toBe(1);
      fireEvent.click(control.getByRole("button", { name: "Retry session" })); await tick();
      expect(reads - heldReads).toBe(1); expect(authority.ready).toBe(true); expect(control.queryByRole("alert")).toBeNull();
      // The next explicit action acquires a new transition, proving the expired owner released its fence.
      fireEvent.click(control.getByRole("button", { name: "Sign out" })); await tick();
      expect(reads - heldReads).toBe(2); expect(posts).toBe(2);
      expect(control.getByRole("status").textContent).toContain("Signed out.");
    } else {
      expect(tokens).toEqual(["fresh-token", "fresh-token"]);
      expect(control.getByRole("status").textContent).toContain("Signed out.");
      expect(control.getByRole("form", { name: "Sign in" })).toBeTruthy();
    }
  } finally {
    await act(async () => body.resolve({ error: { code: "csrf_failed" } }));
    clock.mockRestore(); originalJson.mockRestore(); cloneJson.mockRestore(); cloneRead.mockRestore();
    authorityView.unmount(); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers();
  }
});

it("the monotonic deadline wins before its timer runs and cannot reactivate after a clock reset", async () => {
  const held = deferred<Response>();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => String(input).endsWith("/login") ? held.promise : Response.json(tree)));
  const view = mount(); const control = within(view.container); await control.findByRole("form", { name: "Sign in" });
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  const clock = vi.spyOn(performance, "now");
  try {
    enterSignIn(control);
    clock.mockReturnValue(30_001);
    await act(async () => held.resolve(Response.json({})));
    expect(control.getByRole("alert").textContent).toContain(loginTimeout);
    clock.mockReturnValue(0); await tick();
    expect(control.getByRole("alert").textContent).toContain(loginTimeout);
    expect(control.getByRole("button", { name: "Sign in" })).toHaveProperty("disabled", false);
    expect(control.getByRole("status").textContent).toBe("");
  } finally {
    await act(async () => held.resolve(Response.json({})));
    clock.mockRestore(); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers();
  }
});

it.each(["login transition", "logout initial body", "logout refresh body"])("does not send after the monotonic budget expires during %s before the timer runs", async (stage) => {
  const body = deferred<SessionResponse>(); let reads = 0; let posts = 0; let parsing = false;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) {
      reads++;
      if (stage.startsWith("logout") && reads === (stage.includes("refresh") ? 2 : 1)) {
        const response = Response.json(signedIn); vi.spyOn(response, "json").mockImplementation(() => { parsing = true; return body.promise; }); return response;
      }
      return Response.json(signedIn);
    }
    if (init?.method === "POST") {
      posts++;
      return stage.includes("refresh") && posts === 1 ? Response.json({ error: { code: "csrf_failed" } }, { status: 403 }) : new Response(null, { status: 204 });
    }
    return Response.json(tree);
  }));
  const view = mount(stage.startsWith("login") ? signedOut : signedIn); const control = within(view.container);
  await control.findByRole("button", { name: stage.startsWith("login") ? "Sign in" : "Sign out" });
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  const clock = vi.spyOn(performance, "now");
  const stop = subscribeSessionObservations((observation) => { if (stage.startsWith("login") && observation.session === null) clock.mockReturnValue(30_001); });
  try {
    if (stage.startsWith("login")) enterSignIn(control);
    else {
      fireEvent.click(control.getByRole("button", { name: "Sign out" })); await tick(); expect(parsing).toBe(true);
      clock.mockReturnValue(30_001); await act(async () => body.resolve(signedIn));
    }
    await act(async () => {});
    expect(control.getByRole("region", { name: "Account" }).textContent).toContain(stage.startsWith("login") ? loginTimeout : logoutTimeout);
    expect(posts).toBe(stage.includes("refresh") ? 1 : 0);
  } finally {
    stop(); await act(async () => body.resolve(signedIn)); clock.mockRestore();
    view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers();
  }
});

it.each(["initial", "refreshed"].flatMap((stage) => [false, true].map((expired) => [stage, expired] as const)))(
  "checks the owned deadline at %s CSRF publication (expired: %s)", async (stage, expired) => {
    const body = deferred<SessionResponse>(); let reads = 0; let posts = 0; let parsing = false;
    let authority = { ready: false }; function Authority() { authority = useAdminReadLifetime(); return null; }
    const observations: { session: SessionResponse | null; at: number }[] = [];
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      if (String(input).endsWith("/session")) {
        if (++reads === (stage === "initial" ? 1 : 2)) {
          const response = Response.json(signedIn);
          vi.spyOn(response, "json").mockImplementation(() => { parsing = true; return body.promise; }); return response;
        }
        return Response.json(signedIn);
      }
      if (init?.method === "POST") {
        posts++;
        return stage === "refreshed" && posts === 1 ? Response.json({ error: { code: "csrf_failed" } }, { status: 403 }) : new Response(null, { status: 204 });
      }
      return Response.json(tree);
    }));
    const view = mount(signedIn); const control = within(view.container);
    const authorityView = render(<QueryClientProvider client={view.client}><Authority /></QueryClientProvider>);
    await control.findByRole("button", { name: "Sign out" });
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    const clock = vi.spyOn(performance, "now");
    const stop = subscribeSessionObservations(({ session }) => observations.push({ session, at: performance.now() }));
    try {
      fireEvent.click(control.getByRole("button", { name: "Sign out" })); await tick(); expect(parsing).toBe(true);
      clock.mockReturnValue(29_999);
      await act(async () => {
        body.resolve(signedIn);
        // Body's async continuation checks first; the downstream cache publisher runs after this microtask.
        queueMicrotask(() => clock.mockReturnValue(expired ? 30_001 : 29_999));
      });
      expect(observations.filter(({ session, at }) => session !== null && at >= 30_000)).toEqual([]);
      expect(posts).toBe(expired ? stage === "initial" ? 0 : 1 : stage === "initial" ? 1 : 2);
      if (expired) {
        expect(control.getByRole("alert").textContent).toContain(logoutTimeout);
        expect(control.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false);
        expect(control.getByRole("button", { name: "Retry session" })).toHaveProperty("disabled", false);
        expect(authority.ready).toBe(false);
        clock.mockReturnValue(0); await tick();
        expect(control.getByRole("alert").textContent).toContain(logoutTimeout);
        // A new ordinary reader must not inherit a rejected owned cache promise.
        expect(await csrfToken()).toBe("fresh-token"); expect(reads).toBe(stage === "initial" ? 2 : 3);
        expect(control.getByRole("alert").textContent).toContain(logoutTimeout);
      } else {
        expect(observations.some(({ session, at }) => session === signedIn && at === 29_999)).toBe(true);
        expect(control.getByRole("status").textContent).toContain("Signed out.");
      }
    } finally {
      stop(); await act(async () => body.resolve(signedIn)); clock.mockRestore();
      authorityView.unmount(); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers();
    }
  },
);

const contentTimeout = "Signed out. Content refresh timed out.";
const contentFailure = "Signed out. Some content could not be refreshed.";
const acceptedLogout = "Sign-out was accepted, but your signed-out session could not be confirmed. Retry session to check access.";
const recoveredPage = { id: "01970000-0000-7000-8000-00000000fab2", root: "docs", path: "note.md", slug: "note", url: "/docs/note", title: "Recovered note",
  markdown: "Anonymous first read.", frontmatter: {}, content_hash: "sha256:anonymous", id_materialized: true, commit: null,
  citation: { page_id: "01970000-0000-7000-8000-00000000fab2", heading_id: null, path: "note.md", content_hash: "sha256:anonymous", commit: null, uri: "plainbase://note" } };

function logoutRecoveryFixture(result: number | "held" = 200) {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  const old = deferred<Response>(); const recovery = deferred<Response>();
  let authenticated = true; let reads = 0; let posts = 0; let recoveryResult = result;
  const writes: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(authenticated ? signedIn : signedOut);
    if (url.endsWith("/logout")) { posts++; authenticated = false; return new Response(null, { status: 204 }); }
    if (init?.method && init.method !== "GET") { writes.push(url); throw new Error("Unexpected write"); }
    if (url.includes("/by-path/")) {
      if (++reads === 1) return old.promise;
      if (recoveryResult === "held") return recovery.promise;
      return recoveryResult === 200 ? Response.json(recoveredPage) : Response.json({ error: { code: "refused", message: "Content refused" } }, { status: recoveryResult });
    }
    if (url.includes("/html")) return Response.json({ ...recoveredPage, html: "<p>Anonymous first read.</p>", headings: [] });
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    return Response.json(url.endsWith("/tree") ? tree : recoveredPage);
  }));
  return { old, recovery, get reads() { return reads; }, get posts() { return posts; }, writes,
    setResult: (value: typeof result) => { recoveryResult = value; },
    settle: () => { old.resolve(Response.json({ ...recoveredPage, title: "Stale private note" })); recovery.resolve(Response.json(recoveredPage)); } };
}

it.each([200, 401, 403, 500] as const)("actual logout settles a cancelled uncached router read with anonymous %s", async (status) => {
  const f = logoutRecoveryFixture(status); const view = mount(signedIn, "/docs/note");
  await waitFor(() => expect(f.reads).toBe(1));
  try {
    fireEvent.click(view.getByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(f.reads).toBe(2));
    await waitFor(() => expect(view.client.getQueryState(pageByPathQuery("docs/note").queryKey)?.fetchStatus).toBe("idle"));
    expect(view.client.getQueryState(pageByPathQuery("docs/note").queryKey)?.status).toBe(status === 200 ? "success" : "error");
    expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(signedOut);
    if (status === 500) expect(view.getByRole("alert").textContent).toContain(contentFailure);
    else { expect(within(view.getByRole("region", { name: "Account" })).getByRole("status").textContent).toContain("Signed out."); expect(view.queryByRole("button", { name: "Retry content" })).toBeNull(); }
    const settled = view.client.getQueryState(pageByPathQuery("docs/note").queryKey)!;
    await act(async () => f.old.resolve(Response.json({ ...recoveredPage, title: "Stale private note" })));
    expect(view.client.getQueryState(pageByPathQuery("docs/note").queryKey)?.dataUpdateCount).toBe(settled.dataUpdateCount);
    expect(view.client.getQueryData(pageByPathQuery("docs/note").queryKey)).toBe(settled.data);
    expect(view.queryByText("Stale private note")).toBeNull(); expect(f.posts).toBe(1); expect(f.writes).toEqual([]);
  } finally { await act(async () => f.settle()); view.unmount(); view.client.clear(); }
});

it("keeps published logout authoritative at the recovery deadline and immediately retries only content", async () => {
  const f = logoutRecoveryFixture("held"); const view = mount(signedIn, "/docs/note");
  await waitFor(() => expect(f.reads).toBe(1));
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    fireEvent.click(view.getByRole("button", { name: "Sign out" })); await tick();
    expect(f.reads).toBe(2); await tick(30_000);
    expect(view.getByRole("alert").textContent).toContain(contentTimeout);
    expect(view.queryByText(/cached session could not be verified/)).toBeNull();
    const retry = view.getByRole("button", { name: "Retry content" }); expect(retry).toHaveProperty("disabled", false);
    retry.focus(); f.setResult(200); fireEvent.click(retry); await tick();
    expect(f.reads).toBe(3); expect(f.posts).toBe(1); expect(f.writes).toEqual([]);
    expect(view.queryByRole("button", { name: "Retry content" })).toBeNull();
    expect(within(view.getByRole("region", { name: "Account" })).getByRole("status").textContent).toContain("Signed out.");
    expect(document.activeElement).toBe(view.getByLabelText("Username"));
  } finally { await act(async () => f.settle()); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers(); }
});

it("reports server acknowledgement separately when cancellation times out before anonymous publication", async () => {
  const f = logoutRecoveryFixture(); const view = mount(signedIn, "/docs/note");
  await waitFor(() => expect(f.reads).toBe(1));
  const query = view.client.getQueryCache().find({ queryKey: pageByPathQuery("docs/note").queryKey })!;
  const held = deferred<void>(); const cancel = query.cancel.bind(query);
  const spy = vi.spyOn(query, "cancel").mockImplementation(async (options) => { await cancel(options); await held.promise; });
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    fireEvent.click(view.getByRole("button", { name: "Sign out" })); await tick(); await tick(30_000);
    expect(f.posts).toBe(1); expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(signedIn);
    expect(view.getByRole("alert").textContent).toContain(acceptedLogout);
    expect(view.queryByRole("button", { name: "Retry content" })).toBeNull();
  } finally { spy.mockRestore(); await act(async () => { held.resolve(); f.settle(); }); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers(); }
});

it.each(["external", "unmount"])("retires held logout recovery on %s without late publication", async (boundary) => {
  const f = logoutRecoveryFixture("held"); const view = mount(signedIn, "/docs/note");
  await waitFor(() => expect(f.reads).toBe(1));
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    fireEvent.click(view.getByRole("button", { name: "Sign out" })); await tick(); expect(f.reads).toBe(2);
    if (boundary === "unmount") view.unmount();
    else await act(async () => { observeTransportSession(signedIn); view.client.setQueryData(sessionQuery.queryKey, signedIn); });
    await tick(30_000); await act(async () => f.settle()); await tick();
    expect(view.queryByRole("button", { name: "Retry content" })).toBeNull();
    if (boundary === "external") { expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(signedIn); expect(view.queryByText(contentTimeout)).toBeNull(); }
    expect(f.posts).toBe(1); expect(f.writes).toEqual([]);
  } finally { await act(async () => f.settle()); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers(); }
});

it("keeps one status node and focuses the replacement controls only while the user stays with the action", async () => {
  let authenticated = false;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/login") || url.endsWith("/setup/consume")) { authenticated = true; return new Response(null, { status: url.endsWith("/login") ? 200 : 201 }); }
    if (url.endsWith("/logout")) { authenticated = false; return new Response(null, { status: 204 }); }
    return Response.json(url.endsWith("/session") ? authenticated ? signedIn : signedOut : tree);
  }));
  const view = mount(); await view.findByRole("form", { name: "Sign in" });
  try {
    const status = within(view.getByRole("region", { name: "Account" })).getByRole("status"); expect(status.textContent).toBe("");
    const setup = view.getByRole("button", { name: "Set up an account" }); setup.focus(); fireEvent.click(setup);
    expect(document.activeElement).toBe(view.getByLabelText("Setup token"));
    const cancel = view.getByRole("button", { name: "Cancel" }); cancel.focus(); fireEvent.click(cancel);
    expect(document.activeElement).toBe(view.getByRole("button", { name: "Set up an account" }));
    const signin = view.getByRole("button", { name: "Sign in" }); signin.focus(); enterSignIn(within(view.container));
    await waitFor(() => expect(document.activeElement).toBe(view.getByRole("button", { name: "Sign out" })));
    expect(within(view.getByRole("region", { name: "Account" })).getByRole("status")).toBe(status);
    fireEvent.click(view.getByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(document.activeElement).toBe(view.getByLabelText("Username")));
    expect(within(view.getByRole("region", { name: "Account" })).getByRole("status")).toBe(status);
    fireEvent.click(view.getByRole("button", { name: "Set up an account" }));
    fireEvent.change(view.getByLabelText("Setup token"), { target: { value: "disposable-token" } });
    fireEvent.change(view.getByLabelText("Username"), { target: { value: "reader" } });
    fireEvent.change(view.getByLabelText("Password"), { target: { value: "disposable-password" } });
    view.getByRole("button", { name: "Create account" }).focus(); fireEvent.submit(view.getByRole("form", { name: "Set up an account" }));
    await waitFor(() => expect(document.activeElement).toBe(view.getByRole("button", { name: "Sign out" })));
    expect(within(view.getByRole("region", { name: "Account" })).getByRole("status")).toBe(status);
  } finally { view.unmount(); view.client.clear(); }
});

it("cancels an inactive old prefetch at logout without restarting it", async () => {
  const f = logoutRecoveryFixture(); const view = mount(signedIn, "/docs/note");
  await waitFor(() => expect(f.reads).toBe(1));
  const old = deferred<string>(); let inactiveSignal: AbortSignal | undefined; let inactiveReads = 0;
  const prefetch = view.client.fetchQuery({ queryKey: ["inactive"], queryFn: ({ signal }) => { inactiveSignal = signal; inactiveReads++; return old.promise; } }).catch(() => {});
  try {
    fireEvent.click(view.getByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(f.reads).toBe(2)); await prefetch;
    expect(inactiveSignal?.aborted).toBe(true); expect(inactiveReads).toBe(1);
    await act(async () => old.resolve("old prefetch")); expect(view.client.getQueryData(["inactive"])).toBeUndefined();
  } finally { old.resolve("old prefetch"); await act(async () => f.settle()); view.unmount(); view.client.clear(); await prefetch; }
});

it.each(["same object", "recreated key"])("logout timeout leaves another owner's %s promise running", async (replacement) => {
  const f = logoutRecoveryFixture("held"); const view = mount(signedIn, "/docs/note");
  await waitFor(() => expect(f.reads).toBe(1));
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  const newer = deferred<unknown>(); let signal: AbortSignal | undefined; let done: Promise<unknown> | undefined;
  const key = pageByPathQuery("docs/note").queryKey;
  let stop: (() => void) | undefined;
  try {
    fireEvent.click(view.getByRole("button", { name: "Sign out" })); await tick(); expect(f.reads).toBe(2);
    if (replacement === "recreated key") view.client.removeQueries({ queryKey: key });
    else await view.client.cancelQueries({ queryKey: key });
    const queryFn = ({ signal: value }: { signal: AbortSignal }) => { signal = value; return newer.promise; };
    // Keep a replacement active even if the router has not committed its new observer yet.
    stop = new QueryObserver(view.client, { queryKey: key, queryFn, staleTime: Infinity }).subscribe(() => {});
    done = view.client.fetchQuery({ queryKey: key, queryFn }); await tick();
    await tick(30_000);
    expect(signal?.aborted).toBe(false); expect(view.client.getQueryState(key)?.fetchStatus).toBe("fetching");
    await act(async () => newer.resolve(recoveredPage)); await done; await tick();
    expect(view.client.getQueryData(key)).toEqual(recoveredPage); expect(f.posts).toBe(1);
  } finally { newer.resolve(recoveredPage); await act(async () => f.settle()); await done; stop?.(); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers(); }
});

it("a content retry never releases a second Account control's held login", async () => {
  const f = logoutRecoveryFixture(500); const view = mount(signedIn, "/docs/note");
  await waitFor(() => expect(f.reads).toBe(1));
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  const retry = await view.findByRole("button", { name: "Retry content" });
  const second = render(<QueryClientProvider client={view.client}><AuthControls /></QueryClientProvider>);
  const heldLogin = deferred<Response>(); const original = vi.mocked(fetch).getMockImplementation()!;
  let logins = 0;
  vi.mocked(fetch).mockImplementation(async (input, init) => {
    if (String(input).endsWith("/login")) { logins++; return heldLogin.promise; }
    return original(input, init);
  });
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    f.setResult("held"); fireEvent.click(retry); await tick(); expect(f.reads).toBe(3);
    // Begin the later login near the first retry's deadline, giving it a distinct remaining budget.
    await tick(29_000); enterSignIn(within(second.container)); await tick(); expect(logins).toBe(1);
    await tick(1_000);
    expect(within(second.container).getByRole("button", { name: "Signing in…" })).toHaveProperty("disabled", true);
    const send = vi.fn(async () => new Response(null, { status: 204 }));
    await expect(withCsrf(send)).rejects.toBeInstanceOf(MutationSessionChangedError); expect(send).not.toHaveBeenCalled();
    expect(within(view.container).queryByRole("button", { name: "Retry content" })).toBeNull(); expect(f.posts).toBe(1);
  } finally { await act(async () => { heldLogin.resolve(new Response(null, { status: 401 })); f.settle(); }); second.unmount(); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers(); }
});

it.each(["discussion", "editor"])("confirmed logout recovery keeps the exact %s draft and user-selected focus", async (kind) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  let authenticated = true; let recovering = false; let reads = 0; let posts = 0;
  const held = deferred<Response>(); const ancillary = deferred<string>();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/logout")) { posts++; authenticated = false; return held.promise; }
    if (init?.method && init.method !== "GET") throw new Error("No write replay");
    if (url.endsWith("/session")) return Response.json(authenticated ? signedIn : signedOut);
    if (url.endsWith("/tree")) return Response.json(tree);
    if (url.endsWith("/preview")) return Response.json({ html: "", headings: [] });
    if (url.includes("/html")) return Response.json({ ...recoveredPage, html: "<p>Anonymous first read.</p>", headings: [] });
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    return Response.json(recoveredPage);
  }));
  const view = mount(signedIn, kind === "editor" ? "/docs/note?mode=edit" : "/docs/note");
  let draft: HTMLElement; let editor: EditorView | undefined;
  if (kind === "editor") {
    draft = await waitFor(() => { const node = view.container.querySelector<HTMLElement>(".cm-editor"); expect(node).toBeTruthy(); return node!; });
    editor = EditorView.findFromDOM(draft)!;
    await act(async () => editor!.dispatch({ changes: { from: 0, insert: "Keep confirmed recovery draft. " } }));
  } else {
    fireEvent.click(await view.findByRole("button", { name: "Start a discussion" }));
    draft = view.getByRole("textbox", { name: "Comment" }); fireEvent.change(draft, { target: { value: "Keep confirmed recovery draft." } });
  }
  const old = deferred<string>();
  const observer = new QueryObserver(view.client, { queryKey: ["ancillary-draft"], queryFn: () => { reads++; return recovering ? ancillary.promise : old.promise; } });
  const stop = observer.subscribe(() => {});
  try {
    const signout = view.getByRole("button", { name: "Sign out" }); signout.focus(); fireEvent.click(signout);
    if (editor) editor.focus(); else draft.focus();
    const focused = document.activeElement;
    recovering = true; await act(async () => held.resolve(new Response(null, { status: 204 })));
    await waitFor(() => expect(reads).toBe(2));
    await act(async () => ancillary.resolve("anonymous"));
    await waitFor(() => expect(view.getByLabelText("Username")).toHaveProperty("disabled", false));
    expect(document.activeElement).toBe(focused);
    if (editor) { expect(view.container.querySelector(".cm-editor")).toBe(draft); expect(EditorView.findFromDOM(draft)).toBe(editor); expect(editor.state.doc.toString()).toContain("Keep confirmed recovery draft."); }
    else { expect(view.getByRole("textbox", { name: "Comment" })).toBe(draft); expect(draft).toHaveProperty("value", "Keep confirmed recovery draft."); }
    expect(posts).toBe(1);
  } finally { await act(async () => { held.resolve(new Response(null, { status: 204 })); ancillary.resolve("anonymous"); old.resolve("stale"); }); stop(); view.unmount(); view.client.clear(); }
});

it("content retries keep their own deadline, failure button, and focus without another auth request", async () => {
  const f = logoutRecoveryFixture(500); const view = mount(signedIn, "/docs/note");
  await waitFor(() => expect(f.reads).toBe(1));
  fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  const retry = await view.findByRole("button", { name: "Retry content" });
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    retry.focus(); f.setResult("held"); fireEvent.click(retry); await tick(); expect(f.reads).toBe(3);
    expect(retry.getAttribute("aria-disabled")).toBe("true"); expect(view.getByText("Refreshing content…")).toBeTruthy();
    fireEvent.click(retry); await tick(); expect(f.reads).toBe(3);
    await tick(30_000);
    expect(view.getByRole("button", { name: "Retry content" })).toBe(retry); expect(document.activeElement).toBe(retry);
    expect(view.getByRole("alert").textContent).toContain(contentTimeout); expect(retry).toHaveProperty("disabled", false);
    f.setResult(500); fireEvent.click(retry); await tick();
    expect(view.getByRole("button", { name: "Retry content" })).toBe(retry); expect(document.activeElement).toBe(retry);
    expect(view.getByRole("alert").textContent).toContain(contentFailure);
    f.setResult(200); fireEvent.click(retry); await tick();
    expect(view.queryByRole("button", { name: "Retry content" })).toBeNull(); expect(f.reads).toBe(5); expect(f.posts).toBe(1); expect(f.writes).toEqual([]);
    expect(document.activeElement).toBe(view.getByLabelText("Username"));
  } finally { await act(async () => f.settle()); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers(); }
});

it("newer evidence during post-204 cancellation wins before anonymous publication", async () => {
  const f = logoutRecoveryFixture(); const view = mount(signedIn, "/docs/note");
  await waitFor(() => expect(f.reads).toBe(1));
  const query = view.client.getQueryCache().find({ queryKey: pageByPathQuery("docs/note").queryKey })!;
  const held = deferred<void>(); const started = deferred<void>(); const cancel = query.cancel.bind(query);
  const spy = vi.spyOn(query, "cancel").mockImplementation(async (options) => { await cancel(options); started.resolve(); await held.promise; });
  try {
    fireEvent.click(view.getByRole("button", { name: "Sign out" })); await act(async () => started.promise);
    const newer = { ...signedIn, username: "newer", csrf_token: "newer-token" };
    await act(async () => { observeTransportSession(newer); view.client.setQueryData(sessionQuery.queryKey, newer); held.resolve(); });
    await waitFor(() => expect(view.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false));
    expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(newer); expect(f.posts).toBe(1); expect(f.reads).toBe(1);
    expect(view.queryByRole("button", { name: "Retry content" })).toBeNull(); expect(view.queryByText(/Signed out\. Loaded/)).toBeNull();
  } finally { spy.mockRestore(); await act(async () => { held.resolve(); f.settle(); }); view.unmount(); view.client.clear(); }
});

it.each(["login", "setup", "background", "external"] as const)("a %s completion respects focus deliberately moved to the loaded editor", async (kind) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  const held = deferred<Response>(); let authenticated = false;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/login") || url.endsWith("/setup/consume")) return held.promise;
    if (url.endsWith("/session")) return Response.json(authenticated ? signedIn : signedOut);
    if (url.endsWith("/tree")) return Response.json(tree);
    if (url.endsWith("/preview")) return Response.json({ html: "", headings: [] });
    return Response.json(recoveredPage);
  }));
  const view = mount(signedOut, "/docs/note?mode=edit");
  const node = await waitFor(() => { const node = view.container.querySelector<HTMLElement>(".cm-editor"); expect(node).toBeTruthy(); return node!; });
  const editor = EditorView.findFromDOM(node)!;
  try {
    if (kind === "login") { view.getByRole("button", { name: "Sign in" }).focus(); enterSignIn(within(view.container)); }
    else if (kind === "setup") {
      fireEvent.click(view.getByRole("button", { name: "Set up an account" }));
      fireEvent.change(view.getByLabelText("Setup token"), { target: { value: "disposable" } });
      fireEvent.change(view.getByLabelText("Username"), { target: { value: "reader" } });
      fireEvent.change(view.getByLabelText("Password"), { target: { value: "disposable-password" } });
      view.getByRole("button", { name: "Create account" }).focus(); fireEvent.submit(view.getByRole("form", { name: "Set up an account" }));
    }
    editor.focus(); const focus = document.activeElement; authenticated = kind !== "background";
    if (kind === "external") await act(async () => { observeTransportSession(signedIn); view.client.setQueryData(sessionQuery.queryKey, signedIn); });
    else if (kind === "background") await act(async () => { await view.client.fetchQuery({ ...sessionQuery, staleTime: 0 }); });
    else await act(async () => held.resolve(new Response(null, { status: kind === "setup" ? 201 : 200 })));
    await waitFor(() => expect(view.getByRole("button", { name: kind === "background" ? "Sign in" : "Sign out" })).toHaveProperty("disabled", false));
    expect(view.container.querySelector(".cm-editor")).toBe(node); expect(document.activeElement).toBe(focus);
  } finally { await act(async () => held.resolve(Response.json({}))); view.unmount(); view.client.clear(); }
});

it.each(["setup-open", "cancel", "login", "setup", "logout"] as const)("the focused %s handler hands focus to its owned replacement", async (kind) => {
  let authenticated = kind === "logout";
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/login") || url.endsWith("/setup/consume")) { authenticated = true; return new Response(null, { status: url.endsWith("/login") ? 200 : 201 }); }
    if (url.endsWith("/logout")) { authenticated = false; return new Response(null, { status: 204 }); }
    return Response.json(url.endsWith("/session") ? authenticated ? signedIn : signedOut : tree);
  }));
  const view = mount(authenticated ? signedIn : signedOut);
  await view.findByRole("button", { name: authenticated ? "Sign out" : "Sign in" });
  try {
    if (kind === "logout") { const button = view.getByRole("button", { name: "Sign out" }); button.focus(); fireEvent.click(button); }
    else if (kind === "login") { view.getByRole("button", { name: "Sign in" }).focus(); enterSignIn(within(view.container)); }
    else {
      const open = view.getByRole("button", { name: "Set up an account" }); open.focus(); fireEvent.click(open);
      if (kind === "cancel") { const cancel = view.getByRole("button", { name: "Cancel" }); cancel.focus(); fireEvent.click(cancel); }
      if (kind === "setup") {
        fireEvent.change(view.getByLabelText("Setup token"), { target: { value: "disposable-token" } });
        fireEvent.change(view.getByLabelText("Username"), { target: { value: "reader" } });
        fireEvent.change(view.getByLabelText("Password"), { target: { value: "disposable-password" } });
        view.getByRole("button", { name: "Create account" }).focus(); fireEvent.submit(view.getByRole("form", { name: "Set up an account" }));
      }
    }
    await waitFor(() => expect(document.activeElement).toBe(kind === "setup-open" ? view.getByLabelText("Setup token") :
      kind === "cancel" ? view.getByRole("button", { name: "Set up an account" }) : kind === "logout" ? view.getByLabelText("Username") : view.getByRole("button", { name: "Sign out" })));
  } finally { view.unmount(); view.client.clear(); }
});

it("does not adopt a synchronous external retirement as its own anonymous publication epoch", async () => {
  const f = logoutRecoveryFixture(); const view = mount(signedIn, "/docs/note");
  await waitFor(() => expect(f.reads).toBe(1));
  let observed = false;
  const stop = view.client.getQueryCache().subscribe((event) => {
    if (!observed && event.query.queryKey[0] === "session" && event.type === "updated" && event.action.type === "success" &&
      view.client.getQueryData<SessionResponse>(sessionQuery.queryKey)?.authenticated === false) {
      observed = true;
      observeTransportSession({ ...signedIn, username: "external", csrf_token: "external-token" });
    }
  });
  try {
    fireEvent.click(view.getByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(view.getByRole("button", { name: "Sign in" })).toHaveProperty("disabled", false));
    expect(observed).toBe(true); expect(f.posts).toBe(1);
    expect(within(view.getByRole("region", { name: "Account" })).getByRole("status").textContent).toBe("");
    expect(view.queryByRole("button", { name: "Retry content" })).toBeNull(); expect(f.reads).toBe(1);
    expect(view.getByRole("button", { name: "Retry session" })).toBeTruthy();
  } finally { stop(); await act(async () => f.settle()); view.unmount(); view.client.clear(); }
});

it.each(["B", "anonymous", "unknown", "non-ok", "404", "evicted"] as const)("confirms logout after its owned pre-send %s session observation", async (metadata) => {
  const tokens: (string | null)[] = [];
  const observed = metadata === "B" ? { ...signedIn, username: "B", csrf_token: "B-token" } : signedOut;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session") && metadata === "evicted") {
      const response = Response.json(signedIn); vi.spyOn(response, "json").mockImplementation(async () => { clearCsrfToken(); return signedIn; }); return response;
    }
    if (url.endsWith("/session")) return metadata === "unknown" ? Response.json({ csrf_token: "unverified-token" }) :
      metadata === "non-ok" || metadata === "404" ? new Response(null, { status: metadata === "404" ? 404 : 503 }) : Response.json(observed);
    if (url.endsWith("/logout")) { tokens.push(new Headers(init?.headers).get("X-CSRF-Token")); return new Response(null, { status: 204 }); }
    return Response.json(tree);
  }));
  const view = mount(signedIn);
  try {
    fireEvent.click(await view.findByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(tokens).toHaveLength(1));
    expect(tokens[0]).toBe(metadata === "B" ? "B-token" : metadata === "evicted" ? signedIn.csrf_token : metadata === "unknown" ? "unverified-token" : "");
    await view.findByRole("form", { name: "Sign in" });
    await waitFor(() => expect(view.getByRole("button", { name: "Sign in" })).toHaveProperty("disabled", false));
    expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(signedOut);
    expect(view.getByRole("status").textContent).toContain("Signed out.");
    expect(view.queryByRole("button", { name: "Retry session" })).toBeNull();
  } finally { view.unmount(); view.client.clear(); }
});

it("refuses an independent retirement gap before the logout POST", async () => {
  let posts = 0;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/session")) {
      observeTransportSession({ ...signedIn, username: "C", csrf_token: "C-token" });
      return Response.json({ ...signedIn, username: "B", csrf_token: "B-token" });
    }
    if (url.endsWith("/logout")) { posts++; return new Response(null, { status: 204 }); }
    return Response.json(tree);
  }));
  const view = mount(signedIn);
  try {
    fireEvent.click(await view.findByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(view.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false));
    expect(posts).toBe(0); expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(signedIn);
  } finally { view.unmount(); view.client.clear(); }
});

it("held logout POST followed by external C cannot overwrite C or release a newer pending owner", async () => {
  const held = deferred<Response>(); let posts = 0;
  const b = { ...signedIn, username: "B", csrf_token: "B-token" };
  const c = { ...signedIn, username: "C", csrf_token: "C-token" };
  let current = b;
  let authority!: ReturnType<typeof useAdminReadLifetime>;
  function Probe() { authority = useAdminReadLifetime(); return null; }
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(current);
    if (url.endsWith("/logout")) { posts++; expect(new Headers(init?.headers).get("X-CSRF-Token")).toBe("B-token"); return held.promise; }
    return Response.json(tree);
  }));
  const view = mount(signedIn); const probe = render(<QueryClientProvider client={view.client}><Probe /></QueryClientProvider>);
  let newer: ReturnType<typeof authority.lifetime.begin> | undefined;
  try {
    fireEvent.click(await view.findByRole("button", { name: "Sign out" })); await waitFor(() => expect(posts).toBe(1));
    current = c;
    await act(async () => { observeTransportSession(c); view.client.setQueryData(sessionQuery.queryKey, c); newer = authority.lifetime.begin(); });
    await act(async () => held.resolve(new Response(null, { status: 204 })));
    await waitFor(() => expect(view.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false));
    expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(c); expect(view.queryByText(/Signed out\. Loaded/)).toBeNull();
    await act(async () => { await view.client.fetchQuery({ ...sessionQuery, staleTime: 0 }); });
    expect(authority.ready).toBe(false); expect(authority.uncertain).toBe(false);
    await act(async () => { authority.lifetime.finish(true, newer); newer = undefined; });
    expect(authority.ready).toBe(true); expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(c);
  } finally {
    await act(async () => { held.resolve(new Response(null, { status: 204 })); if (newer) authority.lifetime.finish(false, newer); });
    probe.unmount(); view.unmount(); view.client.clear();
  }
});

it("two retained Retry content callbacks share one owned scope and its timeout leaves a newer promise alone", async () => {
  const f = logoutRecoveryFixture(500); const view = mount(signedIn, "/docs/note");
  await waitFor(() => expect(f.reads).toBe(1));
  const old = deferred<string>(); const other = deferred<string>(); const newer = deferred<unknown>();
  let phase: "old" | "failed" | "held" = "old"; let auxiliaryReads = 0;
  const observer = new QueryObserver(view.client, { queryKey: ["retry-overlap-other"], queryFn: () => {
    auxiliaryReads++; return phase === "old" ? old.promise : phase === "held" ? other.promise : Promise.reject(new Error("Content unavailable"));
  } });
  const stop = observer.subscribe(() => {});
  phase = "failed"; fireEvent.click(view.getByRole("button", { name: "Sign out" }));
  const retry = await view.findByRole("button", { name: "Retry content" });
  const invoke = retainedClick(retry);
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  let fresh: Promise<unknown> | undefined; let signal: AbortSignal | undefined;
  try {
    phase = "held"; f.setResult("held");
    act(() => { invoke(); invoke(); }); await tick();
    expect(f.reads).toBe(3); expect(auxiliaryReads).toBe(3);
    expect(retry.getAttribute("aria-disabled")).toBe("true"); expect(view.getByText("Refreshing content…")).toBeTruthy();
    const key = pageByPathQuery("docs/note").queryKey;
    await act(async () => { await view.client.cancelQueries({ queryKey: key, exact: true }); });
    fresh = view.client.fetchQuery({ queryKey: key, queryFn: ({ signal: value }) => { signal = value; return newer.promise; } });
    await tick(30_000);
    expect(signal?.aborted).toBe(false); expect(view.client.getQueryState(key)?.fetchStatus).toBe("fetching");
    expect(view.getByRole("alert").textContent).toContain(contentTimeout); expect(retry.getAttribute("aria-disabled")).toBeNull();
    await act(async () => newer.resolve(recoveredPage)); await fresh; await tick();
    expect(view.client.getQueryData(key)).toEqual(recoveredPage); expect(f.posts).toBe(1);
  } finally {
    await act(async () => { f.settle(); old.resolve("old"); other.resolve("anonymous"); newer.resolve(recoveredPage); });
    await fresh; stop(); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers();
  }
});

it.each((["B", "anonymous"] as const).flatMap((metadata) => (["transport", "cache", "replacement"] as const).map((nested) => [metadata, nested] as const)))(
  "pre-send %s refuses a nested %s boundary during the single anonymous seed", async (metadata, nested) => {
  const f = logoutRecoveryFixture(); const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation((input, init) => String(input).endsWith("/session") ? Promise.resolve(Response.json(metadata === "B" ?
    { ...signedIn, username: "B", csrf_token: "B-token" } : signedOut)) : original(input, init));
  const view = mount(signedIn, "/docs/note"); await waitFor(() => expect(f.reads).toBe(1));
  let observed = false;
  const stop = view.client.getQueryCache().subscribe((event) => {
    if (observed || event.query.queryKey[0] !== "session" || event.type !== "updated" || event.action.type !== "success" ||
      view.client.getQueryData<SessionResponse>(sessionQuery.queryKey)?.authenticated !== false) return;
    observed = true;
    if (nested === "transport") observeTransportSession(signedOut);
    else {
      if (nested === "replacement") view.client.removeQueries({ queryKey: sessionQuery.queryKey, exact: true });
      view.client.setQueryData(sessionQuery.queryKey, { ...signedOut });
    }
  });
  try {
    fireEvent.click(view.getByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(view.getByRole("button", { name: "Sign in" })).toHaveProperty("disabled", false));
    expect(observed).toBe(true); expect(f.posts).toBe(1); expect(f.reads).toBe(1);
    expect(within(view.getByRole("region", { name: "Account" })).getByRole("status").textContent).toBe("");
    expect(view.queryByRole("button", { name: "Retry content" })).toBeNull();
  } finally { stop(); await act(async () => f.settle()); view.unmount(); view.client.clear(); }
});

it("owned pre-send anonymous evidence retains post-finalization Retry content authority", async () => {
  const f = logoutRecoveryFixture("held"); const original = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation((input, init) => String(input).endsWith("/session") ? Promise.resolve(Response.json(signedOut)) : original(input, init));
  const view = mount(signedIn, "/docs/note"); await waitFor(() => expect(f.reads).toBe(1));
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    fireEvent.click(view.getByRole("button", { name: "Sign out" })); await tick(); expect(f.reads).toBe(2);
    await tick(30_000); expect(view.getByRole("alert").textContent).toContain(contentTimeout);
    f.setResult(200); fireEvent.click(view.getByRole("button", { name: "Retry content" })); await tick();
    expect(f.reads).toBe(3); expect(f.posts).toBe(1); expect(view.queryByRole("button", { name: "Retry content" })).toBeNull();
    expect(within(view.getByRole("region", { name: "Account" })).getByRole("status").textContent).toContain("Signed out.");
    expect(view.queryByRole("button", { name: "Retry session" })).toBeNull();
  } finally { await act(async () => f.settle()); view.unmount(); view.client.clear(); vi.clearAllTimers(); vi.useRealTimers(); }
});

it("a nested independent retirement in its own pre-send observation is not receipt-covered", async () => {
  let authority!: ReturnType<typeof useAdminReadLifetime>; let armed = false; let nested = false; let posts = 0;
  function Probe() { authority = useAdminReadLifetime(); return null; }
  const b = { ...signedIn, username: "B", csrf_token: "B-token" };
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/session")) { const response = Response.json(b); vi.spyOn(response, "json").mockImplementation(async () => { armed = true; return b; }); return response; }
    if (url.endsWith("/logout")) { posts++; return new Response(null, { status: 204 }); }
    return Response.json(tree);
  }));
  const view = mount(signedIn); await view.findByRole("button", { name: "Sign out" });
  const probe = render(<QueryClientProvider client={view.client}><Probe /></QueryClientProvider>);
  const stop = authority.lifetime.subscribe(() => {
    if (armed && !nested) { nested = true; observeTransportSession({ ...signedIn, username: "C", csrf_token: "C-token" }); }
  });
  try {
    fireEvent.click(view.getByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(view.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false));
    expect(nested).toBe(true); expect(posts).toBe(0); expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(signedIn);
  } finally { stop(); probe.unmount(); view.unmount(); view.client.clear(); }
});


it.each([401, 403])("logout preserves cached-success background HTML without anonymous recovery GET %s", async (status) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  const held = deferred<Response>(); let authenticated = true; let reads = 0; let posts = 0; let signal: AbortSignal | undefined;
  const cached = { ...recoveredPage, html: "<p>Cached successful article.</p>", headings: [] };
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(authenticated ? signedIn : signedOut);
    if (url.endsWith("/logout")) { posts++; authenticated = false; return new Response(null, { status: 204 }); }
    if (url.includes("/html")) {
      reads++;
      if (reads === 1) return Response.json(cached);
      if (reads === 2) { signal = init?.signal as AbortSignal; return held.promise; }
      return Response.json({ error: { code: "refused", message: "Anonymous refresh refused" } }, { status });
    }
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    return Response.json(url.endsWith("/tree") ? tree : recoveredPage);
  }));
  const view = mount(signedIn, "/docs/note"); let background: Promise<unknown> | undefined;
  try {
    await view.findByText("Cached successful article.");
    const article = view.container.querySelector("[data-pb-page-article]");
    fireEvent.click(await view.findByRole("button", { name: "Start a discussion" }));
    const draft = view.getByRole("textbox", { name: "Comment" });
    fireEvent.change(draft, { target: { value: "Keep cached-success draft." } });
    const key = pageHtmlQuery(recoveredPage.id, "docs").queryKey;
    const data = view.client.getQueryData(key);
    await act(async () => { background = view.client.refetchQueries({ queryKey: key }); });
    expect(reads).toBe(2);
    fireEvent.click(view.getByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(view.getByLabelText("Username")).toHaveProperty("disabled", false));
    expect(signal?.aborted).toBe(true);
    expect(reads).toBe(2);
    expect(view.client.getQueryState(key)?.status).toBe("success");
    expect(view.client.getQueryData(key)).toBe(data);
    expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
    expect(view.getByRole("textbox", { name: "Comment" })).toBe(draft);
    expect(draft).toHaveProperty("value", "Keep cached-success draft.");
    expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(signedOut);
    expect(posts).toBe(1); expect(view.queryByRole("button", { name: "Retry content" })).toBeNull();
  } finally { await act(async () => held.resolve(Response.json(cached))); await background; view.unmount(); view.client.clear(); }
});

it.each(["deadline", "reconnect"])("logout owns a newly paused recovery through its actual promise until %s", async (completion) => {
  const wasOnline = onlineManager.isOnline(); onlineManager.setOnline(true);
  const f = logoutRecoveryFixture(200); const view = mount(signedIn, "/docs/note");
  let stop = () => {};
  let owned: Promise<unknown> | undefined;
  try {
    await waitFor(() => expect(f.reads).toBe(1));
    const query = view.client.getQueryCache().find({ queryKey: pageByPathQuery("docs/note").queryKey })!;
    const before = query.promise;
    let paused = false;
    stop = view.client.getQueryCache().subscribe((event) => {
      if (!paused && event.query.queryKey[0] === "session" && event.query.state.data === view.client.getQueryData(sessionQuery.queryKey) &&
        (event.query.state.data as SessionResponse | undefined)?.authenticated === false) {
        paused = true; onlineManager.setOnline(false);
      }
    });
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    fireEvent.click(view.getByRole("button", { name: "Sign out" })); await tick();
    expect(paused).toBe(true); expect(query.state.fetchStatus).toBe("paused");
    owned = query.promise; expect(owned).toBeDefined(); expect(owned).not.toBe(before);
    let settled = false; void owned!.then(() => { settled = true; }, () => { settled = true; });
    await tick(); expect(settled).toBe(false); expect(f.reads).toBe(1);
    if (completion === "deadline") {
      await tick(30_000);
      expect(view.getByRole("alert").textContent).toContain(contentTimeout);
      expect(settled).toBe(true); expect(query.state.fetchStatus).toBe("idle");
      expect(view.client.getQueryData(sessionQuery.queryKey)).toEqual(signedOut);
      const retry = view.getByRole("button", { name: "Retry content" }); expect(retry).toHaveProperty("disabled", false);
      await act(async () => { onlineManager.setOnline(true); fireEvent.click(retry); }); await tick();
    } else {
      expect(view.getByLabelText("Username")).toHaveProperty("disabled", true);
      onlineManager.setOnline(true); await tick();
      await owned;
    }
    expect(query.state.status).toBe("success"); expect(f.reads).toBe(2); expect(f.posts).toBe(1);
    expect(view.getByLabelText("Username")).toHaveProperty("disabled", false);
    expect(view.queryByRole("button", { name: "Retry content" })).toBeNull();
  } finally {
    stop(); view.unmount(); view.client.clear(); onlineManager.setOnline(wasOnline);
    await act(async () => f.settle()); await owned?.catch(() => {});
    if (vi.isFakeTimers()) { vi.clearAllTimers(); vi.useRealTimers(); }
  }
});


it.each([false, true])("hands focused reader Retry to the local view only while still owned (move away %s)", async (moveAway) => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  let failed = false; let hold = false; let writes = 0;
  const held = deferred<Response>();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (init?.method && init.method !== "GET") { writes++; throw new Error("No writes"); }
    if (url.endsWith("/session")) return Response.json(signedIn);
    if (url.includes("/by-path/")) {
      if (hold) return held.promise;
      if (failed) return Response.json({ error: { code: "unavailable" } }, { status: 408 });
      return Response.json(recoveredPage);
    }
    if (url.includes("/html")) return Response.json({ ...recoveredPage, html: "<p>Recovery focus article.</p>", headings: [] });
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    return Response.json(tree);
  }));
  const view = mount(signedIn, "/docs/note");
  try {
    await view.findByText("Recovery focus article.");
    fireEvent.click(await view.findByRole("button", { name: "Start a discussion" }));
    const composer = await view.findByRole("textbox", { name: "Comment" });
    fireEvent.change(composer, { target: { value: "Keep exact focus draft" } });
    failed = true;
    await act(async () => { await view.client.refetchQueries({ queryKey: pageByPathQuery("docs/note").queryKey }); });
    const retry = await view.findByRole("button", { name: "Retry page" });
    retry.focus(); hold = true; fireEvent.click(retry);
    if (moveAway) composer.focus();
    await act(async () => { held.resolve(Response.json(recoveredPage)); });
    await waitFor(() => expect(view.queryByRole("button", { name: "Retry page" })).toBeNull());
    expect(view.getByRole("textbox", { name: "Comment" })).toBe(composer);
    expect(composer).toHaveProperty("value", "Keep exact focus draft");
    if (moveAway) expect(document.activeElement).toBe(composer);
    else {
      expect(document.activeElement).toBe(view.container.querySelector("[data-pb-page-article]"));
      expect(view.getByText("Page refreshed.").getAttribute("role")).toBe("status");
    }
    expect(writes).toBe(0);
  } finally { view.unmount(); view.client.clear(); }
});

it("separates retained page lookup and folder listing retries through actual routed GETs", async () => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  let pageFailed = false; let treeFailed = false; let pageReads = 0; let treeReads = 0; let writes = 0;
  const nestedTree: TreeResponse = { roots: [{ ...tree.roots[0], tree: { ...tree.roots[0].tree,
    children: [{ ...tree.roots[0].tree, name: "nested", path: "nested", url: "/docs/nested" }] } }] };
  const heldPage = deferred<Response>(); const heldTree = deferred<Response>();
  let holdPage = false; let holdTree = false;
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method && init.method !== "GET") { writes++; throw new Error("No writes"); }
    const url = String(input);
    if (url.endsWith("/session")) return Response.json(signedIn);
    if (url.includes("/by-path/")) {
      pageReads++; if (holdPage) return heldPage.promise;
      return Response.json({ error: { code: "not_found" } }, { status: pageFailed ? 408 : 404 });
    }
    if (url.includes("/tree")) {
      treeReads++; if (holdTree) return heldTree.promise;
      if (treeFailed) return Response.json({ error: { code: "unavailable" } }, { status: 503 });
    }
    return Response.json(nestedTree);
  }));
  const view = mount(signedIn, "/docs/nested", (qc) => qc.setQueryData(treeQuery.queryKey,nestedTree));
  try {
    await waitFor(() => expect(view.container.querySelector("[data-pb-folder]")).toBeTruthy());
    expect(view.history.location.pathname).toBe("/docs/nested");
    await waitFor(() => expect(view.client.getQueryState(pageByPathQuery("docs/nested").queryKey)?.error).toMatchObject({status:404}));
    pageFailed = true; treeFailed = true;
    await act(async () => { await Promise.all([
      view.client.refetchQueries({ queryKey: pageByPathQuery("docs/nested").queryKey }),
      view.client.refetchQueries({ queryKey: treeQuery.queryKey }),
    ]); });
    const listing = view.container.querySelector("[data-pb-folder]");
    const lookup = await view.findByRole("button", { name: "Retry page lookup" });
    const folder = view.getByRole("button", { name: "Retry folder listing" });
    const before = [pageReads, treeReads]; holdPage = true; holdTree = true;
    lookup.focus(); fireEvent.click(lookup);
    await waitFor(() => expect(pageReads).toBe(before[0] + 1));
    expect(treeReads).toBe(before[1]);
    await act(async () => { heldPage.resolve(Response.json({ error: { code: "not_found" } }, { status: 404 })); });
    await waitFor(() => expect(view.queryByRole("button", { name: "Retry page lookup" })).toBeNull());
    expect(view.getByRole("button", { name: "Retry folder listing" })).toBe(folder);
    folder.focus(); fireEvent.click(folder);
    await waitFor(() => expect(treeReads).toBe(before[1] + 1));
    expect(pageReads).toBe(before[0] + 1);
    await act(async () => { heldTree.resolve(Response.json(nestedTree)); });
    await waitFor(() => expect(view.queryByRole("button", { name: "Retry folder listing" })).toBeNull());
    expect(view.container.querySelector("[data-pb-folder]")).toBe(listing);
    expect(document.activeElement).toBe(listing);
    expect(writes).toBe(0);
  } finally { view.unmount(); view.client.clear(); }
});

it("does not carry A retry focus or recovery status into cached B navigation", async () => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  let failed=false; let hold=false; let heldReads=0;
  const held=deferred<Response>();
  const other={...recoveredPage,id:"01970000-0000-7000-8000-00000000fa88",path:"other.md",url:"/docs/other",title:"Other"};
  vi.stubGlobal("fetch",vi.fn(async(input:RequestInfo|URL)=>{
    const url=String(input);
    if(url.endsWith("/session"))return Response.json(signedIn);
    if(url.includes("/by-path/")) {
      if(url.includes("other"))return Response.json(other);
      if(hold){heldReads++;return held.promise;}
      return failed?Response.json({error:{code:"unavailable"}},{status:408}):Response.json(recoveredPage);
    }
    if(url.includes("/html"))return Response.json({...recoveredPage,html:"<p>Article A.</p>",headings:[]});
    if(url.includes("/discussions?"))return Response.json({discussions:[],next:null,discussions_available:true,reason:null});
    return Response.json(tree);
  }));
  const view=mount(signedIn,"/docs/note");
  try{
    await view.findByText("Article A.");failed=true;
    await act(async()=>{await view.client.refetchQueries({queryKey:pageByPathQuery("docs/note").queryKey});});
    const retry=await view.findByRole("button",{name:"Retry page"});retry.focus();hold=true;fireEvent.click(retry);
    await waitFor(()=>expect(heldReads).toBe(1));
    view.client.setQueryData(pageByPathQuery("docs/other").queryKey,other);
    view.client.setQueryData(pageHtmlQuery(other.id,"docs").queryKey,{...other,html:"<p>Cached article B.</p>",headings:[]});
    await act(async()=>{view.history.push("/docs/other");});
    await view.findByText("Cached article B.");
    const article=view.container.querySelector("[data-pb-page-article]");
    expect(view.queryByText("Page refreshed.")).toBeNull();expect(document.activeElement).not.toBe(article);
    const focus=document.activeElement;
    await act(async()=>{held.resolve(Response.json(recoveredPage));});
    expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
    expect(view.queryByText("Page refreshed.")).toBeNull();expect(document.activeElement).toBe(focus);
    expect(view.history.location.pathname).toBe("/docs/other");
  } finally{view.unmount();view.client.clear();}
});
