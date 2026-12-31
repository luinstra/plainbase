import { createHash } from "node:crypto";
import { undo, undoDepth } from "@codemirror/commands";
import { Transaction } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { act, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { pageByPathQuery, sessionQuery, treeQuery } from "../api/queries";
import type { PageResponse, TreeResponse } from "../api/types";
import { createAppRouter } from "../router";

const ID = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const URL = "/docs/guide";
const tree: TreeResponse = { roots: [{ root: "docs", primary: true, available: true, editable: true,
  tree: { type: "folder", name: "", title: null, description: null, path: "", url: "/docs", page_count: 0, children: [] } }] };
const hashOf = (text: string) => "sha256:" + createHash("sha256").update(text).digest("hex");
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
async function mount(buffer = "---\ntitle: Guide\nstatus: draft\n---\n# Guide\n\nBody.\n", put?: (init: RequestInit) => Promise<Response>) {
  const hash = hashOf(buffer);
  const record: PageResponse = { id: ID, root: "docs", path: "guide.md", slug: "guide", url: URL, title: "Guide", markdown: buffer,
    frontmatter: {}, content_hash: hash, id_materialized: true, commit: null,
    citation: { page_id: ID, heading_id: null, path: "guide.md", content_hash: hash, commit: null, uri: "plainbase://guide" } };
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(treeQuery.queryKey, tree);
  client.setQueryData(sessionQuery.queryKey, { authenticated: false, username: null, csrf_token: null, auth_mode: "off" });
  client.setQueryData(pageByPathQuery("docs/guide").queryKey, record);
  const fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "PUT") return put ? put(init) : json({ content_hash: hashOf(String(init.body)), commit: null });
    if (String(input).includes("/tree")) return json(tree);
    if (String(input).includes("/by-path/")) return json(record);
    return json({ html: "<p>Preview body</p>", headings: [] });
  });
  vi.stubGlobal("fetch", fetch);
  const history = createMemoryHistory({ initialEntries: [URL + "?mode=edit"] });
  const router = createAppRouter(client, history);
  const view = render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>);
  const cm = await waitFor(() => {
    const node = view.container.querySelector<HTMLElement>(".cm-editor");
    expect(node).not.toBeNull(); return EditorView.findFromDOM(node!)!;
  });
  return { view, cm, fetch, hash, history };
}
afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });
/** Lets queued navigations and blockers run before asserting that nothing happened. */
const settle = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));
const LEAVE = "Discard unsaved changes and leave the editor?";
const home = (view: ReturnType<typeof render>) => view.container.querySelector<HTMLAnchorElement>("[data-pb-home]")!;

it("has an explicit Write/Preview switch and keeps source state behind a disabled toolbar", async () => {
  const { view, cm } = await mount();
  expect(view.getByRole("button", { name: "Write" }).getAttribute("aria-pressed")).toBe("true");
  act(() => cm.dispatch({ changes: { from: cm.state.doc.length, insert: "Keep me" }, selection: { anchor: 3 } }));
  const depth = undoDepth(cm.state);
  fireEvent.click(view.getByRole("button", { name: "Preview" }));
  expect(view.getByRole("toolbar")).toBeTruthy();
  expect(view.getByRole("button", { name: "Bold" }).hasAttribute("disabled")).toBe(true);
  expect(cm.dom.closest("[inert]")).not.toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Write" }));
  expect(EditorView.findFromDOM(cm.dom)).toBe(cm);
  expect(cm.state.selection.main.anchor).toBe(3);
  expect(undoDepth(cm.state)).toBe(depth);
  act(() => { undo(cm); });
  expect(cm.state.doc.toString()).not.toContain("Keep me");
  // Lets CodeMirror's animation-frame measure run, so an unhandled layout error fails here.
  await act(() => new Promise<void>((resolve) => setTimeout(resolve, 40)));
});

it.each(["\r\n", "\r", "\r\nsecond\rthird\n"])("preserves original bytes through metadata editing and Discard for %j", async (eol) => {
  const original = `\ufeff---\r\ntitle: Guide\r\nstatus: draft\r\n---\r\n# Guide${eol}Body 😀.${eol}`;
  const { view, cm, fetch, hash } = await mount(original);
  const status = view.container.querySelector<HTMLSelectElement>("[data-pb-field-status]")!;
  act(() => cm.dispatch({ selection: { anchor: 2 } }));
  const depth = undoDepth(cm.state);
  fireEvent.change(status, { target: { value: "review" } });
  expect(cm.state.selection.main.anchor).toBe(2);
  expect(undoDepth(cm.state)).toBe(depth);
  fireEvent.click(view.container.querySelector("[data-pb-save]")!);
  await waitFor(() => expect(fetch.mock.calls.some(([, init]) => init?.method === "PUT")).toBe(true));
  const first = fetch.mock.calls.find(([, init]) => init?.method === "PUT")![1]!;
  const saved = original.replace("status: draft", "status: review");
  expect(first.body).toBe(saved);
  expect((first.headers as Record<string, string>)["if-match"]).toBe(`"${hash}"`);
  await waitFor(() => expect(view.container.querySelector<HTMLButtonElement>("[data-pb-save]")?.disabled).toBe(true));
  act(() => cm.dispatch({ changes: { from: cm.state.doc.length, insert: "Changed" } }));
  fireEvent.click(view.getByRole("button", { name: "Discard" }));
  fireEvent.click(await view.findByRole("button", { name: "Discard changes" }));
  await waitFor(() => expect(cm.state.doc.toString()).not.toContain("Changed"));
  expect(fetch.mock.calls.filter(([, init]) => init?.method === "PUT")).toHaveLength(1);
  fireEvent.change(view.container.querySelector("[data-pb-field-status]")!, { target: { value: "active" } });
  fireEvent.click(view.container.querySelector("[data-pb-save]")!);
  await waitFor(() => expect(fetch.mock.calls.filter(([, init]) => init?.method === "PUT")).toHaveLength(2));
  const second = fetch.mock.calls.filter(([, init]) => init?.method === "PUT")[1][1]!;
  expect(second.body).toBe(original.replace("status: draft", "status: active"));
  expect((second.headers as Record<string, string>)["if-match"]).toBe(`"${hashOf(saved)}"`);
});

it("uses one guarded shortcut save and keeps newer edits unsaved while a request settles", async () => {
  let complete!: (response: Response) => void;
  const pending = new Promise<Response>((resolve) => { complete = resolve; });
  const { view, cm, fetch, history } = await mount(undefined, () => pending);
  expect(view.getByRole("status", { name: "Save state" }).textContent).toBe("Saved");
  act(() => cm.dispatch({ changes: { from: cm.state.doc.length, insert: "First" } }));
  expect(view.getByRole("status", { name: "Save state" }).textContent).toBe("Unsaved changes");
  cm.focus();
  fireEvent.keyDown(cm.contentDOM, { key: "s", ctrlKey: true });
  fireEvent.keyDown(cm.contentDOM, { key: "s", ctrlKey: true });
  await waitFor(() => expect(fetch.mock.calls.filter(([, init]) => init?.method === "PUT")).toHaveLength(1));
  expect(view.getByRole("status", { name: "Save state" }).textContent).toBe("Saving");
  expect(view.getByRole("button", { name: "Discard" }).hasAttribute("disabled")).toBe(true);
  fireEvent.click(home(view));
  await settle();
  expect(history.location.href).toBe(URL + "?mode=edit");
  expect(view.queryByRole("dialog")).toBeNull();
  act(() => cm.dispatch({ changes: { from: cm.state.doc.length, insert: "Second" } }));
  await act(async () => complete(json({ content_hash: hashOf("sent"), commit: null })));
  await waitFor(() => expect(view.getByRole("status", { name: "Save state" }).textContent).toBe("Unsaved changes"));
});

it("edits metadata from chips below the bar and flushes a pending tag through the save shortcut", async () => {
  const { view, cm, fetch } = await mount();
  expect(view.container.querySelector("[data-pb-edit-rail]")).toBeNull();
  const trigger = view.getByText("Tags", { selector: "summary span" });
  fireEvent.click(trigger);
  const input = view.getByRole("textbox", { name: "Add tag" });
  input.focus();
  fireEvent.change(input, { target: { value: "pending-tag" } });
  fireEvent.keyDown(input, { key: "s", metaKey: true });
  await waitFor(() => expect(fetch.mock.calls.some(([, init]) => init?.method === "PUT")).toBe(true));
  expect(String(fetch.mock.calls.find(([, init]) => init?.method === "PUT")![1]!.body)).toContain("pending-tag");
  expect(EditorView.findFromDOM(cm.dom)).toBe(cm);
});

it("automatically checks the current Write buffer and clears stale diagnostics before debounce", async () => {
  const { view, cm, fetch } = await mount("Text [lost](missing.md)\n");
  fetch.mockImplementation(async (input) => {
    if (String(input).includes("/preview")) return json({ html: '<p><span data-pb-link-error="not_found" data-pb-link-src="5-23" data-pb-link-target="missing.md">lost</span></p>', headings: [] });
    return json(tree);
  });
  act(() => cm.dispatch({ changes: { from: cm.state.doc.length, insert: " " } }));
  await waitFor(() => expect(view.getByRole("status", { name: "Link checks" }).textContent).toBe("1 line needs attention"));
  await waitFor(() => expect(view.getByRole("button", { name: "Broken link: missing.md" })).toBeTruthy());
  expect(view.container.querySelector("[data-pb-preview]")).toBeNull();
  act(() => cm.dispatch({ changes: { from: 0, to: cm.state.doc.length, insert: "No link" } }));
  expect(view.queryByRole("button", { name: "Broken link: missing.md" })).toBeNull();
  expect(view.getByRole("status", { name: "Link checks" }).textContent).toBe("Checking links…");
});

it("groups formatting controls and shows source line numbers", async () => {
  const { view } = await mount();
  for (const name of ["Block style", "Inline", "Lists", "Insert"]) expect(view.getByRole("group", { name })).toBeTruthy();
  expect(view.container.querySelector(".cm-lineNumbers")).not.toBeNull();
  expect(view.getByRole("button", { name: "Bold" }).title).toContain("⌘B");
});

it("restores the saved CAS token after a conflict and respects canceled Discard", async () => {
  let calls = 0;
  const original = "# Guide\nOriginal\n";
  const { view, cm, fetch, hash } = await mount(original, async () => ++calls === 1
    ? json({ error: { code: "conflict", reason: "content_changed", message: "Changed elsewhere", current_hash: hashOf("other"), current_content: "other", current_path: null } }, 409)
    : json({ content_hash: hashOf("saved"), commit: null }));
  act(() => cm.dispatch({ changes: { from: cm.state.doc.length, insert: "Unsaved" } }));
  fireEvent.click(view.container.querySelector("[data-pb-save]")!);
  await waitFor(() => expect(view.container.querySelector("[data-pb-conflict]")).not.toBeNull());
  fireEvent.click(view.getByRole("button", { name: "Discard" }));
  fireEvent.click(await view.findByRole("button", { name: "Keep editing" }));
  await waitFor(() => expect(view.queryByRole("dialog")).toBeNull());
  await settle();
  expect(cm.state.doc.toString()).toContain("Unsaved");
  fireEvent.click(view.getByRole("button", { name: "Discard" }));
  fireEvent.click(await view.findByRole("button", { name: "Discard changes" }));
  await waitFor(() => expect(cm.state.doc.toString()).toBe(original));
  expect(fetch.mock.calls.filter(([, init]) => init?.method === "PUT")).toHaveLength(1);
  act(() => cm.dispatch({ changes: { from: cm.state.doc.length, insert: "New edit" } }));
  fireEvent.click(view.container.querySelector("[data-pb-save]")!);
  await waitFor(() => expect(fetch.mock.calls.filter(([, init]) => init?.method === "PUT")).toHaveLength(2));
  const second = fetch.mock.calls.filter(([, init]) => init?.method === "PUT")[1][1]!;
  expect((second.headers as Record<string, string>)["if-match"]).toBe(`"${hash}"`);
});

it("flushes a pending tag before deciding whether Discard needs confirmation", async () => {
  const { view, fetch } = await mount();
  fireEvent.click(view.getByText("Tags", { selector: "summary span" }));
  const input = view.getByRole("textbox", { name: "Add tag" });
  input.focus();
  fireEvent.change(input, { target: { value: "draft-tag" } });
  fireEvent.click(view.getByRole("button", { name: "Discard" }));
  await view.findByRole("dialog", { name: "Discard unsaved changes?" });
  fireEvent.click(view.getByRole("button", { name: "Discard changes" }));
  await waitFor(() => expect(view.getByRole("status", { name: "Save state" }).textContent).toBe("Saved"));
  expect(view.container.querySelector<HTMLInputElement>("[data-pb-tag-add]")?.value).toBe("");
  expect(fetch.mock.calls.filter(([, init]) => init?.method === "PUT")).toHaveLength(0);
});

it("aborts superseded diagnostics, ignores late results and reports an unavailable check", async () => {
  const { view, cm, fetch } = await mount("[a](x)\n");
  let finish!: (response: Response) => void;
  let signal: AbortSignal | null | undefined;
  fetch.mockImplementation(async (input, init) => {
    if (!String(input).includes("/preview")) return json(tree);
    if (String(init?.body).includes("held")) {
      signal = init?.signal;
      return new Promise<Response>((resolve) => { finish = resolve; });
    }
    return json({ error: { code: "unavailable", message: "Unavailable" } }, 503);
  });
  act(() => cm.dispatch({ changes: { from: cm.state.doc.length, insert: "held" } }));
  await waitFor(() => expect(signal).toBeTruthy());
  act(() => cm.dispatch({ changes: { from: 0, to: cm.state.doc.length, insert: "New source" } }));
  await waitFor(() => expect(signal?.aborted).toBe(true));
  await act(async () => finish(json({ html: '<span data-pb-link-error="not_found" data-pb-link-src="0-6" data-pb-link-target="x">a</span>', headings: [] })));
  await waitFor(() => expect(view.getByRole("status", { name: "Link checks" }).textContent).toBe("Link checks unavailable"));
  expect(view.queryByRole("button", { name: "Broken link: x" })).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Preview" }));
  expect(view.container.querySelector("[data-pb-preview]")?.textContent).toContain("Preview unavailable");
});

it("asks before a link leaves an editor whose only change is a focused tag draft", async () => {
  const { view, history } = await mount();
  fireEvent.click(view.getByText("Tags", { selector: "summary span" }));
  const input = view.getByRole("textbox", { name: "Add tag" });
  input.focus();
  fireEvent.change(input, { target: { value: "draft-tag" } });
  fireEvent.click(home(view));
  await view.findByRole("dialog", { name: LEAVE });
  fireEvent.click(view.getByRole("button", { name: "Keep editing" }));
  await waitFor(() => expect(view.queryByRole("dialog")).toBeNull());
  await settle();
  expect(history.location.href).toBe(URL + "?mode=edit");
  fireEvent.click(home(view));
  await view.findByRole("dialog", { name: LEAVE });
  fireEvent.click(view.getByRole("button", { name: "Discard changes" }));
  await waitFor(() => expect(view.container.querySelector("[data-pb-editor]")).toBeNull());
});

it("leaves a clean editor through a link without asking", async () => {
  const { view } = await mount();
  fireEvent.click(home(view));
  await waitFor(() => expect(view.container.querySelector("[data-pb-editor]")).toBeNull());
  expect(view.queryByRole("dialog")).toBeNull();
});

it("refuses a second way out while the first question is open", async () => {
  const { view, cm, history } = await mount();
  act(() => cm.dispatch({ changes: { from: cm.state.doc.length, insert: "Draft" } }));
  fireEvent.click(view.getByRole("button", { name: "Done editing" }));
  await view.findByRole("dialog", { name: LEAVE });
  fireEvent.click(home(view));
  await settle();
  fireEvent.click(view.getByRole("button", { name: "Discard changes" }));
  await waitFor(() => expect(view.container.querySelector("[data-pb-editor]")).toBeNull());
  await settle();
  expect(history.location.href).toBe(URL);
});

it("refuses the navigation an open question was asking about when the editor goes away", async () => {
  const { view, cm, history } = await mount();
  act(() => cm.dispatch({ changes: { from: cm.state.doc.length, insert: "Draft" } }));
  expect(history._getBlockers()).toHaveLength(1);
  const asked = vi.spyOn(history._getBlockers()[0], "blockerFn");
  fireEvent.click(home(view));
  await view.findByRole("dialog", { name: LEAVE });
  view.unmount();
  const unanswered = new Promise((resolve) => setTimeout(resolve, 50, "unanswered"));
  expect(await Promise.race([asked.mock.results[0].value, unanswered])).toBe(true);
  expect(history.location.href).toBe(URL + "?mode=edit");
  history.push("/docs");
  expect(history.location.href).toBe("/docs");
});

it("keeps the search shortcut shut while a leave question is open", async () => {
  const { view, cm } = await mount();
  act(() => cm.dispatch({ changes: { from: cm.state.doc.length, insert: "Draft" } }));
  fireEvent.click(view.getByRole("button", { name: "Done editing" }));
  await view.findByRole("dialog", { name: LEAVE });
  fireEvent.keyDown(document, { key: "k", metaKey: true });
  expect(view.queryByRole("dialog", { name: "Search your docs" })).toBeNull();
});

type Mounted = Awaited<ReturnType<typeof mount>>;
const insert = (cm: EditorView, from: number, text: string, time = Date.now()) =>
  act(() => cm.dispatch({ changes: { from, insert: text }, annotations: Transaction.time.of(time) }));
/** Bounded, because an undo that queues another undoable change would never reach the start. */
const undoToStart = (cm: EditorView) => {
  for (let step = 0; step < 100 && undoDepth(cm.state) > 0; step++) act(() => { undo(cm); });
};
const saveState = (view: Mounted["view"]) => view.getByRole("status", { name: "Save state" }).textContent;
async function save({ view, fetch }: Mounted) {
  fireEvent.click(view.container.querySelector("[data-pb-save]")!);
  await waitFor(() => expect(fetch.mock.calls.some(([, init]) => init?.method === "PUT")).toBe(true));
  return fetch.mock.calls.find(([, init]) => init?.method === "PUT")![1]!.body;
}
/** A page that is not back to its opening bytes fails on the text it would save. */
async function expectSaved(page: Mounted, original: string) {
  // Read before the save below, which would itself make the page read as saved.
  const state = saveState(page.view);
  if (state !== "Saved") expect(await save(page)).toBe(original);
  expect(state).toBe("Saved");
}
async function discardChanges(view: Mounted["view"]) {
  fireEvent.click(view.getByRole("button", { name: "Discard" }));
  fireEvent.click(await view.findByRole("button", { name: "Discard changes" }));
  await waitFor(() => expect(saveState(view)).toBe("Saved"));
}
const RULED = "intro\n\n---\n\nrest\n";
const CLOSED_AT_EOF = "---\r\ntitle: T\r\n---";

describe.each(["\r\n", "\r"])("a page whose line endings are all %j", (eol) => {
  const original = ["\ufeff---", "title: Guide", "---", "# Guide", "", "Body.", ""].join(eol);

  it("saves a body edit without touching any other byte", async () => {
    const page = await mount(original);
    insert(page.cm, page.cm.state.doc.toString().indexOf("Body"), "X");
    expect(await save(page)).toBe(original.replace("Body", "XBody"));
  });

  it("reads as saved again once the edit is undone", async () => {
    const page = await mount(original);
    insert(page.cm, page.cm.state.doc.toString().indexOf("Body"), "X");
    expect(saveState(page.view)).toBe("Unsaved changes");
    act(() => { undo(page.cm); });
    await expectSaved(page, original);
  });

  it("gives a new line the page's own ending", async () => {
    const page = await mount(original);
    insert(page.cm, page.cm.state.doc.toString().indexOf("Body"), "\n");
    expect(await save(page)).toBe(original.replace("Body", `${eol}Body`));
  });

  it("keeps the ending after the whole body is replaced", async () => {
    const page = await mount(`one${eol}two${eol}`);
    act(() => page.cm.dispatch({ changes: { from: 0, to: page.cm.state.doc.length } }));
    insert(page.cm, 0, "a\nb");
    expect(await save(page)).toBe(`a${eol}b`);
  });
});

it("normalizes mixed line endings to LF on a body edit", async () => {
  const page = await mount("---\r\ntitle: Guide\r\n---\r\none\r\ntwo\rthree\n");
  insert(page.cm, page.cm.state.doc.length, "X");
  expect(await save(page)).toBe("---\r\ntitle: Guide\r\n---\r\none\ntwo\nthree\nX");
});

it("starts the body on its own line below a closer that ends the file", async () => {
  const page = await mount(CLOSED_AT_EOF);
  insert(page.cm, 0, "X");
  expect(await save(page)).toBe(`${CLOSED_AT_EOF}\r\nX`);
});

it("keeps front matter that ends the file when the first body edit is undone", async () => {
  const page = await mount(CLOSED_AT_EOF);
  insert(page.cm, 0, "X");
  act(() => { undo(page.cm); });
  await expectSaved(page, CLOSED_AT_EOF);
});

it("undoes an edit that turns the top of the body into front matter", async () => {
  const page = await mount(RULED);
  insert(page.cm, 0, "---\n");
  act(() => { undo(page.cm); });
  await expectSaved(page, RULED);
});

it.each([false, true])("undoes front matter typed into the body, with a property set in it: %s", async (setsOwner) => {
  const original = "Body text\n";
  const page = await mount(original);
  Array.from("---\nstatus: x\n---\n").forEach((character, index) => insert(page.cm, index, character));
  if (setsOwner) fireEvent.change(page.view.container.querySelector("[data-pb-field-owner]")!, { target: { value: "Ada" } });
  undoToStart(page.cm);
  await expectSaved(page, original);
});

it("undoes a property that ends like the opener of the pasted front matter it is set in", async () => {
  const original = "Body\n";
  const page = await mount(original);
  insert(page.cm, 0, "---\n---\n");
  fireEvent.change(page.view.container.querySelector("[data-pb-field-owner]")!, { target: { value: "Ops---" } });
  undoToStart(page.cm);
  await expectSaved(page, original);
});

it("brings back a discarded edit that had turned the top of the body into front matter", async () => {
  const page = await mount(RULED);
  // Old enough that history cannot join the edit with the Discard.
  insert(page.cm, 0, "---\n", Date.now() - 5000);
  await discardChanges(page.view);
  act(() => { undo(page.cm); });
  expect(page.cm.state.doc.toString()).toBe(`---\n${RULED}`);
  expect(saveState(page.view)).toBe("Unsaved changes");
  undoToStart(page.cm);
  await expectSaved(page, RULED);
});

it("brings back typing discarded straight away with one undo", async () => {
  const { view, cm } = await mount("one\n");
  // A time ahead of the clock keeps the Discard inside history's joining window on a slow runner.
  insert(cm, cm.state.doc.length, "two", Date.now() + 60_000);
  await discardChanges(view);
  act(() => { undo(cm); });
  expect(cm.state.doc.toString()).toBe("one\ntwo");
  expect(saveState(view)).toBe("Unsaved changes");
});

it("keeps the selection on its text when a property goes into front matter pasted above it", async () => {
  const { view, cm } = await mount("Body text\n");
  insert(cm, 0, "---\n---\n");
  act(() => cm.dispatch({ selection: { anchor: 8, head: 12 } }));
  fireEvent.change(view.container.querySelector("[data-pb-field-owner]")!, { target: { value: "A" } });
  fireEvent.click(view.getByRole("button", { name: "Link" }));
  expect(cm.state.doc.toString()).toBe("---\nowner: A\n---\n[Body](url) text\n");
});

it("keeps the selection on its text when Discard restores text just above it", async () => {
  const { view, cm } = await mount("# Title\nBody\n");
  act(() => cm.dispatch({ changes: { from: 0, to: 8 } }));
  act(() => cm.dispatch({ selection: { anchor: 4, head: 0 } }));
  await discardChanges(view);
  const { anchor, head } = cm.state.selection.main;
  fireEvent.click(view.getByRole("button", { name: "Link" }));
  expect(cm.state.doc.toString()).toBe("# Title\n[Body](url)\n");
  expect([anchor, head]).toEqual([12, 8]);
});

it("leaves the closing fence selected when a property goes in above it", async () => {
  const { view, cm } = await mount("Body text\n");
  insert(cm, 0, "---\n---\n");
  act(() => cm.dispatch({ selection: { anchor: 4, head: 7 } }));
  fireEvent.change(view.container.querySelector("[data-pb-field-owner]")!, { target: { value: "A" } });
  const { from, to } = cm.state.selection.main;
  expect(cm.state.doc.toString()).toBe("---\nowner: A\n---\nBody text\n");
  expect([from, to]).toEqual([13, 16]);
});

it("does not split a character when Discard moves the start of the selection", async () => {
  const { view, cm } = await mount("one 🔔 three\n");
  // Both emoji end with the same UTF-16 unit, so the changed text ends inside a character.
  act(() => cm.dispatch({ changes: { from: 4, to: 6, insert: "XY🤔" }, selection: { anchor: 5, head: 14 } }));
  await discardChanges(view);
  fireEvent.click(view.getByRole("button", { name: "Link" }));
  expect(cm.state.doc.toString()).toBe("one 🔔[ three](url)\n");
});

it("leaves a usable cursor when Discard replaces the text around the selection", async () => {
  const { view, cm } = await mount("one 😀 three\n");
  // Both emoji start with the same UTF-16 unit, so the changed text begins inside a character.
  act(() => cm.dispatch({ changes: { from: 4, to: 6, insert: "😁 XY" }, selection: { anchor: 7, head: 8 } }));
  await discardChanges(view);
  fireEvent.click(view.getByRole("button", { name: "Link" }));
  expect(cm.state.doc.toString()).toBe("one [](url)😀 three\n");
});

it.each(["typed", "pasted"])("marks a broken link on its own line below front matter %s into the body", async (entry) => {
  const { view, cm, fetch } = await mount("Text [lost](missing.md)\n");
  const block = "---\nstatus: x\n---\n";
  const from = block.length + "Text ".length;
  fetch.mockImplementation(async (input) => String(input).includes("/preview")
    ? json({ html: `<p><span data-pb-link-error="not_found" data-pb-link-src="${from}-${from + 18}" data-pb-link-target="missing.md">lost</span></p>`, headings: [] })
    : json(tree));
  if (entry === "pasted") insert(cm, 0, block);
  else Array.from(block).forEach((character, index) => insert(cm, index, character));
  fireEvent.click(await view.findByRole("button", { name: "Broken link: missing.md" }));
  expect(cm.state.doc.lineAt(cm.state.selection.main.head).text).toBe("Text [lost](missing.md)");
});
