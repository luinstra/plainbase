import { notifyManager, QueryClient, QueryClientProvider, QueryObserver } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { act, cleanup, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { clearCsrfToken, MutationSessionChangedError, withCsrf } from "../api/csrf";
import { getJson } from "../api/client";
import { sessionQuery, treeQuery } from "../api/queries";
import { useAdminReadLifetime } from "../api/adminReadLifetime";
import { observeTransportSession } from "../api/sessionObservation";
import type { SessionResponse, TreeResponse } from "../api/types";
import { AuthControls } from "../components/AuthControls";
import { createAppRouter } from "../router";

const anonymous: SessionResponse = { authenticated: false, username: null, csrf_token: null, auth_mode: "builtin" };
const authenticated: SessionResponse = { authenticated: true, username: "new-reader", csrf_token: "fresh", auth_mode: "builtin" };
const success = "Account created. You are signed in. Your open drafts are still here.";
const accepted = "Account setup was accepted, but your signed-in session could not be confirmed. Retry session to check access.";
const uncertain = "Account setup could not be confirmed. It may have completed. Retry session to check access.";
const timeout = "Account setup timed out. It may have completed. Retry session to check access.";
const credentials = { token: "sentinel-setup-secret", username: "new-reader", password: "sentinel-password" };
const clients: QueryClient[] = [];

function clientFor(session: SessionResponse | null = anonymous) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  if (session) client.setQueryData(sessionQuery.queryKey, session);
  clients.push(client);
  return client;
}
function mount(session: SessionResponse = anonymous, client = clientFor(session)) {
  const view = render(<QueryClientProvider client={client}><AuthControls /></QueryClientProvider>);
  return { ...view, control: within(view.container), client };
}
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>((done) => { resolve = done; }); return { promise, resolve }; }
const tick = (ms = 0) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
type Control = ReturnType<typeof within>;
function fillSetup(control: Control) {
  fireEvent.click(control.getByRole("button", { name: "Set up an account" }));
  fireEvent.change(control.getByLabelText("Setup token"), { target: { value: credentials.token } });
  fireEvent.change(control.getByLabelText("Username"), { target: { value: credentials.username } });
  fireEvent.change(control.getByLabelText("Password"), { target: { value: credentials.password } });
  return control.getByRole("form", { name: "Set up an account" });
}
afterEach(() => {
  cleanup(); clients.splice(0).forEach((client) => client.clear());
  vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); clearCsrfToken();
  notifyManager.setScheduler((callback) => setTimeout(callback, 0));
});

it("explicitly replaces Sign in with one accessible setup form and clears separate secrets on Cancel", () => {
  const { control } = mount();
  fireEvent.change(control.getByLabelText("Password"), { target: { value: "sign-in-only" } });
  fireEvent.click(control.getByRole("button", { name: "Set up an account" }));
  expect(control.queryByRole("form", { name: "Sign in" })).toBeNull();
  expect(control.getAllByLabelText("Username")).toHaveLength(1);
  expect(control.getAllByLabelText("Password")).toHaveLength(1);
  const token = control.getByLabelText("Setup token"); const password = control.getByLabelText("Password");
  expect(token).toHaveProperty("type", "password"); expect(token).toHaveProperty("autocomplete", "off");
  expect(password).toHaveProperty("type", "password"); expect(password).toHaveProperty("autocomplete", "new-password");
  expect(password).toHaveProperty("value", "");
  expect(control.getByText(/token.*server administrator/i)).toBeTruthy();
  for (const label of ["Setup token", "Username", "Password"]) expect(control.getByLabelText(label)).toHaveProperty("required", true);
  fireEvent.change(token, { target: { value: credentials.token } });
  fireEvent.change(password, { target: { value: credentials.password } });
  fireEvent.change(control.getByLabelText("Username"), { target: { value: credentials.username } });
  fireEvent.click(control.getByRole("button", { name: "Cancel" }));
  expect(control.getByRole("form", { name: "Sign in" })).toBeTruthy();
  expect(control.getByLabelText("Password")).toHaveProperty("value", "");
  fireEvent.click(control.getByRole("button", { name: "Set up an account" }));
  expect(control.getByLabelText("Setup token")).toHaveProperty("value", "");
  expect(control.getByLabelText("Password")).toHaveProperty("value", "");
  expect(control.getByLabelText("Username")).toHaveProperty("value", credentials.username);
});

it.each([authenticated, { ...anonymous, auth_mode: "proxy" }, { ...authenticated, auth_mode: "proxy" }, { ...anonymous, auth_mode: "off" }] as SessionResponse[])(
  "has no setup entry for $auth_mode authenticated=$authenticated", (session) => {
    expect(mount(session).control.queryByRole("button", { name: "Set up an account" })).toBeNull();
  },
);
it("does not offer setup without session evidence", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response(null, { status: 503 })));
  const view = mount(anonymous, clientFor(null));
  await view.control.findByText("Could not check sign-in. Your open drafts are still here.");
  expect(view.control.queryByRole("button", { name: "Set up an account" })).toBeNull();
});

it.each(["Setup token", "Username", "Password"])("refuses a setup submit missing required %s without a POST", (label) => {
  const fetcher = vi.fn(); vi.stubGlobal("fetch", fetcher);
  const { control } = mount(); const form = fillSetup(control);
  fireEvent.change(control.getByLabelText(label), { target: { value: "" } });
  fireEvent.submit(form);
  expect(fetcher).not.toHaveBeenCalled();
});

it("sends one exact relative JSON POST for synchronous duplicate submits and disables pending controls", async () => {
  const held = deferred<Response>(); let signal: AbortSignal | undefined;
  const posts: { url: string; init: RequestInit | undefined }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") { posts.push({ url: String(input), init }); signal = init.signal as AbortSignal; return held.promise; }
    return Response.json(authenticated);
  }));
  const { control } = mount(); const form = fillSetup(control);
  act(() => { fireEvent.submit(form); fireEvent.submit(form); });
  expect(posts).toHaveLength(1); expect(posts[0].url).toBe("/api/v1/setup/consume");
  expect(posts[0].init?.headers).toEqual({ "content-type": "application/json" });
  expect(JSON.parse(String(posts[0].init?.body))).toEqual(credentials); expect(signal?.aborted).toBe(false);
  for (const label of ["Setup token", "Username", "Password"]) expect(control.getByLabelText(label)).toHaveProperty("disabled", true);
  expect(control.getByRole("button", { name: "Cancel" })).toHaveProperty("disabled", true);
  expect(control.getByRole("button", { name: "Creating account…" })).toHaveProperty("disabled", true);
  await act(async () => held.resolve(Response.json({}, { status: 201 })));
  await control.findByText(success);
});

it("waits for authenticated verification and ancillary recovery before announcing account creation", async () => {
  const session = deferred<Response>(); const recovery = deferred<Response>(); let recovering = false; let verifying = false;
  const client = clientFor();
  const observer = new QueryObserver(client, { queryKey: ["recovery"], retry: false, queryFn: () => getJson("/recovery") });
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") return Response.json({ csrf_token: "not-session-proof" }, { status: 201 });
    if (String(input).endsWith("/session")) { verifying = true; return session.promise; }
    if (recovering) return recovery.promise;
    throw new Error("Initial ancillary failure");
  }));
  const stop = observer.subscribe(() => {});
  const { control } = mount(anonymous, client);
  await waitFor(() => expect(observer.getCurrentResult().isError).toBe(true));
  recovering = true; fireEvent.submit(fillSetup(control));
  await waitFor(() => expect(verifying).toBe(true)); expect(control.queryByText(success)).toBeNull();
  await act(async () => session.resolve(Response.json(authenticated)));
  await waitFor(() => expect(client.getQueryState(["recovery"])?.fetchStatus).toBe("fetching"));
  expect(control.queryByText(success)).toBeNull();
  await act(async () => recovery.resolve(Response.json({ recovered: true })));
  await control.findByText(success); stop();
});

it.each([200, 204, 400, 409, 401, 403, 415, 421, 429, 500, 503, "network"] as const)("maps setup %s to fixed feedback without exposing details or replaying the POST", async (status) => {
  let posts = 0; let reads = 0;
  const message = status === 400 ? "Setup was refused. Check the token and account details with your administrator." :
    status === 409 ? "That username is already in use. Choose another username." :
    status === 401 || status === 403 || status === 415 ? "The server refused account setup. Retry session to check access." :
    status === 421 ? "Account setup was refused for this connection. Retry session to check access." :
    status === 429 ? "Too many setup attempts. Wait a moment and try again." : uncertain;
  vi.stubGlobal("fetch", vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") {
      posts++;
      if (status === "network") throw new TypeError(credentials.token);
      return status === 204 ? new Response(null, { status }) : Response.json({ error: { code: "csrf_failed", message: `${credentials.token} ${credentials.password}` } }, { status });
    }
    reads++; return Response.json(authenticated);
  }));
  const { control, container } = mount(); fireEvent.submit(fillSetup(control));
  await waitFor(() => expect(control.getByRole("alert").firstChild?.textContent).toBe(message));
  expect(container.textContent).not.toContain(credentials.token); expect(container.textContent).not.toContain(credentials.password);
  expect(control.getByLabelText("Setup token")).toHaveProperty("value", "");
  expect(control.getByLabelText("Password")).toHaveProperty("value", ""); expect(posts).toBe(1); expect(reads).toBe(0);
  fireEvent.click(control.getByRole("button", { name: "Retry session" }));
  await control.findByRole("button", { name: "Sign out" });
  await waitFor(() => expect(control.queryByRole("alert")).toBeNull());
  expect(posts).toBe(1); expect(reads).toBe(1); expect(control.queryByText(success)).toBeNull();
});

it.each(["anonymous", "malformed", "failed"])("never confirms exact 201 with %s session verification", async (kind) => {
  vi.stubGlobal("fetch", vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") return Response.json({ csrf_token: "not-proof" }, { status: 201 });
    return kind === "failed" ? new Response(null, { status: 503 }) : Response.json(kind === "anonymous" ? anonymous : { authenticated: true, csrf_token: "not-proof" });
  }));
  const { control } = mount(); fireEvent.submit(fillSetup(control));
  await waitFor(() => expect(control.getByRole("alert").firstChild?.textContent).toBe(accepted));
  expect(control.queryByText(success)).toBeNull();
});

it.each(["POST", "body", "verification", "ancillary"])("bounds held setup %s at the total deadline, clears secrets, and ignores late continuation", async (stage) => {
  const held = deferred<Response>(); const body = deferred<unknown>(); let signal: AbortSignal | undefined; let posts = 0; let hold = false; let healthy = false;
  const client = clientFor();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") {
      posts++; signal = init.signal as AbortSignal;
      if (posts > 1) return Response.json({}, { status: 201 });
      if (stage === "POST") return held.promise;
      if (stage === "body") { const response = new Response(null, { status: 400 }); vi.spyOn(response, "json").mockReturnValue(body.promise); return response; }
      return Response.json({}, { status: 201 });
    }
    if (String(input).endsWith("/session")) return stage === "verification" && !healthy ? held.promise : Response.json(healthy ? anonymous : authenticated);
    if (hold && !healthy) return held.promise;
    throw new Error("Initial ancillary failure");
  }));
  const observer = new QueryObserver(client, { queryKey: ["recovery"], retry: false, queryFn: () => getJson("/recovery") });
  const stop = stage === "ancillary" ? observer.subscribe(() => {}) : () => {};
  const view = mount(anonymous, client); const { control } = view;
  if (stage === "ancillary") await waitFor(() => expect(observer.getCurrentResult().isError).toBe(true));
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  hold = true; fireEvent.submit(fillSetup(control)); await tick(29_999);
  expect(control.queryByText(timeout)).toBeNull();
  await tick(1); expect(control.getByRole("alert").firstChild?.textContent).toBe(timeout); expect(signal?.aborted).toBe(true);
  if (stage !== "ancillary") {
    expect(control.getByLabelText("Setup token")).toHaveProperty("value", ""); expect(control.getByLabelText("Password")).toHaveProperty("value", "");
    expect(control.getByRole("button", { name: "Cancel" })).toHaveProperty("disabled", false);
  }
  healthy = true; await act(async () => { held.resolve(Response.json(authenticated)); body.resolve({ error: { message: credentials.token } }); }); await tick();
  expect(control.getByRole("alert").firstChild?.textContent).toBe(timeout); expect(posts).toBe(1);
  fireEvent.click(control.getByRole("button", { name: "Retry session" })); await tick();
  expect(control.queryByRole("alert")).toBeNull(); expect(posts).toBe(1);
  // A fresh setup obtains the released transition; the explicit retry above never submits credentials.
  const form = control.queryByRole("form", { name: "Set up an account" }) ?? fillSetup(control);
  fireEvent.change(control.getByLabelText("Setup token"), { target: { value: credentials.token } });
  fireEvent.change(control.getByLabelText("Password"), { target: { value: credentials.password } });
  fireEvent.submit(form); await tick(); expect(posts).toBe(2);
  stop(); view.unmount(); vi.clearAllTimers();
});

it.each(["POST", "verification"])("unmount aborts held setup %s and prevents late requests or success", async (stage) => {
  const held = deferred<Response>(); let signal: AbortSignal | undefined; let reads = 0;
  vi.stubGlobal("fetch", vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") { signal = init.signal as AbortSignal; return stage === "POST" ? held.promise : Response.json({}, { status: 201 }); }
    reads++; return held.promise;
  }));
  const view = mount(); fireEvent.submit(fillSetup(view.control));
  if (stage === "verification") await waitFor(() => expect(reads).toBe(1));
  view.unmount(); expect(signal?.aborted).toBe(true); const before = reads;
  await act(async () => held.resolve(Response.json(authenticated, { status: 201 })));
  expect(reads).toBe(before); expect(view.container.textContent).toBe("");
});

it("locally refuses setup while another mounted login owns the transition without releasing that owner", async () => {
  const held = deferred<Response>(); const posts: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") { posts.push(String(input)); return held.promise; }
    return Response.json(authenticated);
  }));
  const one = mount(); const two = mount();
  fireEvent.change(one.control.getByLabelText("Username"), { target: { value: "reader" } });
  fireEvent.change(one.control.getByLabelText("Password"), { target: { value: "password" } });
  fireEvent.submit(one.control.getByRole("form", { name: "Sign in" }));
  fireEvent.submit(fillSetup(two.control));
  await two.control.findByText(new MutationSessionChangedError().message);
  expect(posts).toEqual(["/api/v1/login"]);
  await expect(withCsrf(async () => new Response())).rejects.toBeInstanceOf(MutationSessionChangedError);
  await act(async () => held.resolve(Response.json({})));
  await one.control.findByText("Signed in. Your open drafts are still here.");
});

it.each(["authentication", "proxy", "off"])("clears setup secrets after observed %s and returns to Sign in when applicable again", async (change) => {
  const view = mount(); fillSetup(view.control);
  await act(async () => view.client.setQueryData(sessionQuery.queryKey, change === "authentication" ? authenticated : { ...anonymous, auth_mode: change }));
  await waitFor(() => expect(view.control.queryByRole("form", { name: "Set up an account" })).toBeNull());
  await act(async () => view.client.setQueryData(sessionQuery.queryKey, anonymous));
  await view.control.findByRole("form", { name: "Sign in" });
  fireEvent.click(view.control.getByRole("button", { name: "Set up an account" }));
  expect(view.control.getByLabelText("Setup token")).toHaveProperty("value", "");
  expect(view.control.getByLabelText("Password")).toHaveProperty("value", "");
});

it("an externally retired setup cannot erase a newer login password or end its transition", async () => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  const old = deferred<Response>(); const newer = deferred<Response>();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") return String(input).endsWith("/consume") ? old.promise : newer.promise;
    return Response.json(authenticated);
  }));
  const view = mount(); fireEvent.submit(fillSetup(view.control));
  await act(async () => { observeTransportSession(authenticated); view.client.setQueryData(sessionQuery.queryKey, authenticated); });
  await act(async () => old.resolve(Response.json({}, { status: 201 })));
  await act(async () => view.client.setQueryData(sessionQuery.queryKey, anonymous));
  await view.control.findByRole("form", { name: "Sign in" });
  fireEvent.change(view.control.getByLabelText("Password"), { target: { value: "newer-password" } });
  fireEvent.submit(view.control.getByRole("form", { name: "Sign in" }));
  expect(view.control.getByLabelText("Password")).toHaveProperty("value", "newer-password");
  await expect(withCsrf(async () => new Response())).rejects.toBeInstanceOf(MutationSessionChangedError);
  expect(view.control.queryByText(success)).toBeNull();
  await act(async () => newer.resolve(Response.json({})));
  await view.control.findByText("Signed in. Your open drafts are still here.");
});

it.each(["setup", "login"])("a late timed-out setup cannot clear newer %s credentials or release its transition", async (kind) => {
  const old = deferred<Response>(); const newer = deferred<Response>(); let posts = 0;
  vi.stubGlobal("fetch", vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") return ++posts === 1 ? old.promise : newer.promise;
    return Response.json(authenticated);
  }));
  const view = mount(); const { control } = view;
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  fireEvent.submit(fillSetup(control)); await tick(30_000);
  if (kind === "login") fireEvent.click(control.getByRole("button", { name: "Cancel" }));
  else fireEvent.change(control.getByLabelText("Setup token"), { target: { value: "newer-token" } });
  fireEvent.change(control.getByLabelText("Username"), { target: { value: "newer-user" } });
  fireEvent.change(control.getByLabelText("Password"), { target: { value: "newer-password" } });
  fireEvent.submit(control.getByRole("form", { name: kind === "login" ? "Sign in" : "Set up an account" }));
  expect(posts).toBe(2);
  await act(async () => old.resolve(Response.json({}, { status: 201 }))); await tick();
  expect(control.getByLabelText("Username")).toHaveProperty("value", "newer-user");
  expect(control.getByLabelText("Password")).toHaveProperty("value", "newer-password");
  if (kind === "setup") expect(control.getByLabelText("Setup token")).toHaveProperty("value", "newer-token");
  expect(control.queryByText(success)).toBeNull();
  await expect(withCsrf(async () => new Response())).rejects.toBeInstanceOf(MutationSessionChangedError);
  await act(async () => newer.resolve(Response.json({}, { status: kind === "setup" ? 201 : 200 }))); await tick();
  expect(control.getByRole("status").textContent).toBe(kind === "setup" ? success : "Signed in. Your open drafts are still here.");
  view.unmount(); vi.clearAllTimers();
});

it.each(["setup", "login"])("withdraws %s success once a changed-identity refetch makes the session uncertain", async (kind) => {
  const other: SessionResponse = { ...authenticated, username: "other-reader", csrf_token: "other" };
  let current = authenticated;
  vi.stubGlobal("fetch", vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") return Response.json({}, { status: kind === "setup" ? 201 : 200 });
    return Response.json(current);
  }));
  const view = mount(); const { control } = view;
  if (kind === "setup") fireEvent.submit(fillSetup(control));
  else {
    fireEvent.change(control.getByLabelText("Username"), { target: { value: credentials.username } });
    fireEvent.change(control.getByLabelText("Password"), { target: { value: credentials.password } });
    fireEvent.submit(control.getByRole("form", { name: "Sign in" }));
  }
  const notice = kind === "setup" ? success : "Signed in. Your open drafts are still here.";
  await control.findByText(notice);
  current = other;
  await act(async () => { await view.client.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  await control.findByRole("button", { name: "Retry session" });
  expect(control.queryByText("Signed in.")).toBeNull();
  expect(control.queryByText(notice)).toBeNull();
  // A later ordinary read clears uncertainty without verification; the announcement must not return with it.
  await act(async () => { await view.client.refetchQueries({ queryKey: sessionQuery.queryKey }); });
  await control.findByText("Signed in.");
  expect(control.queryByText(notice)).toBeNull();
});

it("a superseded setup cannot confirm identity and later same-client verification restores authority", async () => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  const held = deferred<Response>(); let posted = false; let holdRecovery = false; let authority = { ready: false };
  function Authority() { authority = useAdminReadLifetime(); return null; }
  const client = clientFor();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") { posted = true; return Response.json({}, { status: 201 }); }
    if (String(input).endsWith("/session")) return Response.json(authenticated);
    if (holdRecovery) return held.promise;
    throw new Error("Initial recovery failure");
  }));
  const observer = new QueryObserver(client, { queryKey: ["recovery"], retry: false, queryFn: () => getJson("/recovery") });
  const stop = observer.subscribe(() => {});
  const one = mount(anonymous, client);
  const two = render(<QueryClientProvider client={client}><AuthControls /><Authority /></QueryClientProvider>); const second = within(two.container);
  await waitFor(() => expect(observer.getCurrentResult().isError).toBe(true));
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  holdRecovery = true; fireEvent.submit(fillSetup(one.control)); await tick(); expect(posted).toBe(true);
  expect(authority.ready).toBe(false);
  // Retire the old setup's epoch before releasing its ancillary query.
  holdRecovery = false;
  await act(async () => client.setQueryData(sessionQuery.queryKey, { ...authenticated, username: "new-session" })); await tick();
  await act(async () => { observeTransportSession({ ...authenticated, username: "new-session" }); held.resolve(Response.json({})); }); await tick();
  expect(one.control.queryByText(success)).toBeNull();
  fireEvent.click(second.getByRole("button", { name: "Retry session" })); await tick();
  expect(authority.ready).toBe(true);
  expect(second.queryByRole("alert")).toBeNull();
  stop(); one.unmount(); two.unmount(); vi.clearAllTimers();
});

it("preserves the actual routed article, draft node, value and URL through account setup", async () => {
  notifyManager.setScheduler((callback) => queueMicrotask(callback));
  const page = { id: "01970000-0000-7000-8000-00000000fa06", root: "docs", path: "note.md", url: "/docs/note", title: "Note",
    markdown: "Setup article.", frontmatter: {}, content_hash: "sha256:setup", id_materialized: true, commit: null };
  const tree: TreeResponse = { roots: [{ root: "docs", primary: true, available: true, editable: true,
    tree: { type: "folder", name: "", title: null, description: null, path: "", url: "/docs", page_count: 1, children: [] } }] };
  let created = false; let authority = { ready: false }; function Authority() { authority = useAdminReadLifetime(); return null; }
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/consume")) { created = true; return Response.json({}, { status: 201 }); }
    if (url.endsWith("/session")) return Response.json(created ? authenticated : anonymous);
    if (url.includes("/tree")) return Response.json(tree);
    if (url.includes("/html")) return Response.json({ ...page, html: "<p>Setup article.</p>", headings: [] });
    if (url.includes("/discussions?")) return Response.json({ discussions: [], next: null, discussions_available: true, reason: null });
    return Response.json(page);
  }));
  const client = clientFor(); client.setQueryData(treeQuery.queryKey, tree);
  const history = createMemoryHistory({ initialEntries: ["/docs/note"] }); const router = createAppRouter(client, history);
  const view = render(<QueryClientProvider client={client}><RouterProvider router={router} /><Authority /></QueryClientProvider>);
  const control = within(view.container); await control.findByText("Setup article.");
  const article = view.container.querySelector("[data-pb-page-article]");
  fireEvent.click(await control.findByRole("button", { name: "Start a discussion" }));
  const draft = await control.findByRole("textbox", { name: "Comment" });
  fireEvent.change(draft, { target: { value: "Keep my setup draft" } });
  fireEvent.submit(fillSetup(control)); await control.findByText(success);
  expect(view.container.querySelector("[data-pb-page-article]")).toBe(article);
  expect(control.getByRole("textbox", { name: "Comment" })).toBe(draft); expect(draft).toHaveProperty("value", "Keep my setup draft");
  expect(history.location.href).toBe("/docs/note"); expect(authority.ready).toBe(true);
});
