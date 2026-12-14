import { EditorView } from "@codemirror/view";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { act, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { pageByPathQuery, pageHtmlQuery, treeQuery } from "../api/queries";
import type { PageResponse, TreeResponse } from "../api/types";
import { createAppRouter } from "../router";
import { primePageDiscussionLists } from "./pageDiscussionFixture";

const emptyTree: TreeResponse = { roots: [{ root: "docs", available: true, editable: true, primary: true, tree: { type: "folder", name: "", title: null, description: null, path: "", url: "/docs", page_count: 0, children: [] } }] };

/**
 * W6 editor (D-1/D-4/D-5 acceptance #1, #1b, #5). The `?mode=edit` dispatch reaches `<EditorPage>`,
 * a debounced edit POSTs `/api/v1/preview`, a save PUTs `/api/v1/pages/{id}?root={root}` with the buffer + the
 * `If-Match` base_hash, and the editor surfaces its stable selectors. The buffer is seeded from the
 * primed `pageByPathQuery` cache; only the preview/PUT calls hit the (mocked) network.
 */

const ID = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const BUFFER = "---\nid: 0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a\ntitle: Deploy Guide\n---\n\n# Deploy Guide\n\nbody.\n";
// The byte-fidelity guard recomputes sha256(utf8(markdown)) and compares it to content_hash; for a
// valid page the read path serves both off the SAME bytes, so this is the EXACT hash of BUFFER. The
// fixture must carry it (a wrong hash would trip the guard and disable Save on a normal page).
const HASH = "sha256:5df17ea6dababd5ad54c0f365a1a1cbf02f304c48db492b8046f2c0d2341534e";

function pageResponse(url: string | null): PageResponse {
  return {
    id: ID,
    root: "docs",
    path: "guides/deploy-guide.md",
    slug: "deploy-guide",
    url,
    title: "Deploy Guide",
    markdown: BUFFER,
    frontmatter: {},
    content_hash: HASH,
    id_materialized: true,
    commit: null,
    citation: { page_id: ID, heading_id: null, path: "guides/deploy-guide.md", content_hash: HASH, commit: null, uri: `plainbase://${ID}@${HASH}` },
  };
}

function renderEditorAt(initialPath: string, prime: (qc: QueryClient) => void) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  queryClient.setQueryData(treeQuery.queryKey, emptyTree);
  prime(queryClient);
  const history = createMemoryHistory({ initialEntries: [initialPath] });
  const router = createAppRouter(queryClient, history);
  const view = render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  return { history, view, queryClient };
}

function jsonResponse(body: unknown, status = 200, headers: Record<string, string> = {}) {
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json", ...headers } });
}

/** Drives a real edit through the mounted CodeMirror view (the contenteditable is not state-bearing). */
async function appendToEditor(view: ReturnType<typeof render>, text: string) {
  const dom = await waitFor(() => {
    const editor = view.container.querySelector<HTMLElement>("[data-pb-codemirror] .cm-editor");
    expect(editor).not.toBeNull();
    return editor!;
  });
  const cm = EditorView.findFromDOM(dom)!;
  await act(async () => {
    cm.dispatch({ changes: { from: cm.state.doc.length, insert: text } });
  });
}

/** Lets queued navigations and blockers run before asserting that nothing happened. */
const settle = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));
const LEAVE = "Discard unsaved changes and leave the editor?";

afterEach(() => vi.unstubAllGlobals());

describe("W6 editor", () => {
  it("keeps Done separate from modes and asks in the app before leaving a dirty draft", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse({ html: "", headings: [] })));
    const confirm = vi.fn();
    vi.stubGlobal("confirm", confirm);
    const { view, history } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
    });
    await appendToEditor(view, "Keep this draft.\n");
    const viewAction = view.container.querySelector<HTMLButtonElement>("[data-pb-editor] [data-pb-view-page]");
    expect(viewAction).not.toBeNull();
    expect(view.getByRole("button", { name: "Done editing" })).toBe(viewAction);
    expect(viewAction?.textContent).toBe("Done");
    expect(viewAction?.parentElement?.getAttribute("role")).toBe("group");
    expect(viewAction?.parentElement?.getAttribute("aria-label")).toBe("Finish editing");
    expect(viewAction?.closest('[aria-label="Editor mode"]')).toBeNull();
    expect(view.container.querySelector("[data-pb-header] [data-pb-view-page]")).toBeNull();
    fireEvent.click(viewAction!);
    expect(confirm).not.toHaveBeenCalled();
    await view.findByRole("dialog", { name: LEAVE });
    fireEvent.click(view.getByRole("button", { name: "Keep editing" }));
    await waitFor(() => expect(view.queryByRole("dialog")).toBeNull());
    await settle();
    expect(history.location.href).toBe("/docs/guides/deploy-guide?mode=edit");
    expect(view.container.querySelector("[data-pb-codemirror]")?.textContent).toContain("Keep this draft.");

    fireEvent.click(viewAction!);
    fireEvent(await view.findByRole("dialog", { name: LEAVE }), new Event("cancel", { cancelable: true }));
    await waitFor(() => expect(view.queryByRole("dialog")).toBeNull());
    await settle();
    expect(history.location.href).toBe("/docs/guides/deploy-guide?mode=edit");

    fireEvent.click(viewAction!);
    await view.findByRole("dialog", { name: LEAVE });
    fireEvent.click(view.getByRole("button", { name: "Discard changes" }));
    await waitFor(() => expect(history.location.href).toBe("/docs/guides/deploy-guide"));
    expect(confirm).not.toHaveBeenCalled();
  });

  it("keeps a dirty draft without asking when the page's canonical address moves", async () => {
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => jsonResponse(String(input).includes("/by-path/")
      ? pageResponse("/docs/guides/moved") : { html: "", headings: [] })));
    const { view, history, queryClient } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
    });
    await appendToEditor(view, "Keep this draft.\n");
    act(() => queryClient.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/moved")));
    await waitFor(() => expect(history.location.href).toBe("/docs/guides/moved?mode=edit"));
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(view.container.querySelector("[data-pb-codemirror]")?.textContent).toContain("Keep this draft.");
  });

  it("uses the addressed space and authored folder display labels in inert editor breadcrumbs", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse({ html: "", headings: [] })));
    const { view } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
      qc.setQueryData(treeQuery.queryKey, { roots: [{ ...emptyTree.roots[0], displayName: "Documentation", tree: { ...emptyTree.roots[0].tree,
        children: [{ type: "folder", name: "guides", title: "Team handbook", path: "guides", children: [], page_count: 1, url: "/docs/guides", description: null }] } }] });
    });
    const breadcrumb = await waitFor(() => {
      const node = view.container.querySelector("[data-pb-editor-path]"); expect(node).not.toBeNull(); return node!;
    });
    expect(breadcrumb.textContent).toBe("Documentation/Team handbook/Deploy Guide");
    expect(breadcrumb.querySelector("a")).toBeNull();
    expect(breadcrumb.getAttribute("title")).toBe("docs/guides/deploy-guide.md");
  });

  it("mounting /docs/<path>?mode=edit renders the editor seeded with the page markdown", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse({ html: "", headings: [] })));
    const { view } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-editor]")).not.toBeNull());
    expect(view.container.querySelector("[data-pb-codemirror]")?.textContent).toContain("# Deploy Guide");
  });

  it("reads a page from a read-only root even with mode=edit", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse({ html: "", headings: [] })));
    const url = "/handbook/guides/deploy-guide";
    const page = { ...pageResponse(url), root: "handbook" };
    const { view } = renderEditorAt(url + "?mode=edit", (qc) => {
      const docs = emptyTree.roots[0];
      qc.setQueryData(treeQuery.queryKey, { roots: [
        docs, { ...docs, root: "handbook", primary: false, editable: false, tree: { ...docs.tree, url: "/handbook" } },
      ] });
      qc.setQueryData(pageByPathQuery("handbook/guides/deploy-guide").queryKey, page);
      qc.setQueryData(pageHtmlQuery(page.id, page.root).queryKey, { ...page, html: "<h1>Deploy Guide</h1>", headings: [] });
    });
    await waitFor(() => expect(view.container.querySelector("[data-pb-editor], .pb-prose h1")).not.toBeNull());
    expect(view.container.querySelector("[data-pb-editor]")).toBeNull();
    expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain("Deploy Guide");
  });

  it("mounts the editor when a tree refresh makes the root editable", async () => {
    const readOnly = { roots: [{ ...emptyTree.roots[0], editable: false }] };
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) =>
      jsonResponse(input === "/api/v1/tree" ? emptyTree : { html: "", headings: [] })));
    const path = "docs/guides/deploy-guide";
    const page = pageResponse(`/${path}`);
    const { view, queryClient } = renderEditorAt(`/${path}?mode=edit`, (qc) => {
      qc.setQueryData(treeQuery.queryKey, readOnly);
      qc.setQueryData(pageByPathQuery(path).queryKey, page);
      qc.setQueryData(pageHtmlQuery(page.id, page.root).queryKey, { ...page, html: "<h1>Deploy Guide</h1>", headings: [] });
      primePageDiscussionLists(qc);
    });
    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toBe("Deploy Guide"));
    expect(view.container.querySelector("[data-pb-editor]")).toBeNull();
    expect(view.container.querySelector("[data-pb-new-page]")).toBeNull();

    await act(async () => { await queryClient.refetchQueries({ queryKey: treeQuery.queryKey }); });
    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page]")).not.toBeNull());

    expect(view.container.querySelector("[data-pb-editor]")).not.toBeNull();
  });

  it("keeps the editor and its draft when a tree refresh makes the root read-only", async () => {
    const readOnly = { roots: [{ ...emptyTree.roots[0], editable: false }] };
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) =>
      jsonResponse(input === "/api/v1/tree" ? readOnly : { html: "", headings: [] })));
    const path = "docs/guides/deploy-guide";
    const { view, queryClient } = renderEditorAt(`/${path}?mode=edit`, (qc) => {
      qc.setQueryData(pageByPathQuery(path).queryKey, pageResponse(`/${path}`));
    });
    await appendToEditor(view, "Keep this draft.\n");
    const editor = view.container.querySelector("[data-pb-editor]");
    expect(editor).not.toBeNull();
    expect(view.container.querySelector("[data-pb-new-page]")).not.toBeNull();

    await act(async () => { await queryClient.refetchQueries({ queryKey: treeQuery.queryKey }); });
    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page]")).toBeNull());

    expect(view.container.querySelector("[data-pb-editor]")).toBe(editor);
    expect(view.container.querySelector("[data-pb-codemirror]")?.textContent).toContain("Keep this draft.");
  });

  it("renders the stable editor selectors", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse({ html: "", headings: [] })));
    const { view } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-editor]")).not.toBeNull());
    // Preview is on-demand: hidden by default, revealed by the toggle as an overlay over the body editor.
    expect(view.container.querySelector("[data-pb-preview]")).toBeNull();
    expect(view.container.querySelector("[data-pb-preview-toggle]")).not.toBeNull();
    expect(view.container.querySelector("[data-pb-save]")).not.toBeNull();
    fireEvent.click(view.container.querySelector<HTMLButtonElement>("[data-pb-preview-toggle]")!);
    await waitFor(() => expect(view.container.querySelector("[data-pb-preview]")).not.toBeNull());
  });

  it("a debounced edit POSTs /api/v1/preview and renders the returned html in the preview pane", async () => {
    const fetchSpy = vi.fn(async (input: RequestInfo | URL, _init?: RequestInit) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.includes("/api/v1/preview")) return jsonResponse({ html: "<p>rendered preview</p>", headings: [] });
      return jsonResponse({ html: "", headings: [] });
    });
    vi.stubGlobal("fetch", fetchSpy);
    const { view } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-editor]")).not.toBeNull());
    // Open the preview pane (off by default) so the gated fetch fires and the returned html renders.
    fireEvent.click(view.container.querySelector<HTMLButtonElement>("[data-pb-preview-toggle]")!);
    await waitFor(() => expect(view.container.querySelector("[data-pb-preview] .pb-prose")?.textContent).toContain("rendered preview"));
    const previewCall = fetchSpy.mock.calls.find(([input]) => (typeof input === "string" ? input : input.toString()).includes("/api/v1/preview"));
    expect(previewCall).toBeDefined();
    expect((previewCall![1] as RequestInit).headers).toMatchObject({ "content-type": "text/markdown" });
  });

  it("save PUTs /api/v1/pages/{id}?root= with the buffer body and the If-Match base_hash", async () => {
    const nextHash = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    const fetchSpy = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      if (init?.method === "PUT") return jsonResponse({ content_hash: nextHash, commit: null });
      return jsonResponse({ html: "", headings: [] });
    });
    vi.stubGlobal("fetch", fetchSpy);
    const { view } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
    });

    await appendToEditor(view, "more.\n");

    const save = await waitFor(() => {
      const btn = view.container.querySelector<HTMLButtonElement>("[data-pb-save]")!;
      expect(btn.disabled).toBe(false);
      return btn;
    });
    fireEvent.click(save);

    const putCall = await waitFor(() => {
      const call = fetchSpy.mock.calls.find(([, init]) => (init as RequestInit | undefined)?.method === "PUT");
      expect(call).toBeDefined();
      return call!;
    });
    // The WHOLE url, `?root=` included: a save is the one request that can put bytes in the wrong root,
    // and a `toContain` of the path alone stays green while the pin silently goes missing.
    expect(typeof putCall[0] === "string" ? putCall[0] : putCall[0].toString()).toBe(`/api/v1/pages/${ID}?root=docs`);
    const headers = (putCall[1] as RequestInit).headers as Record<string, string>;
    expect(headers["if-match"]).toBe(`"${HASH}"`);
    expect(headers["content-type"]).toBe("text/markdown");
  });

  it("a successful save invalidates the by-path URL-splat key, NOT the .md content path (FIX 2)", async () => {
    const nextHash = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    const fetchSpy = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      if (init?.method === "PUT") return jsonResponse({ content_hash: nextHash, commit: null });
      return jsonResponse({ html: "", headings: [] });
    });
    vi.stubGlobal("fetch", fetchSpy);
    const { view, queryClient } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
    });
    const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries");

    await appendToEditor(view, "more.\n");
    const save = await waitFor(() => {
      const btn = view.container.querySelector<HTMLButtonElement>("[data-pb-save]")!;
      expect(btn.disabled).toBe(false);
      return btn;
    });
    fireEvent.click(save);

    await waitFor(() => {
      const keys = invalidateSpy.mock.calls.map(([arg]) => JSON.stringify((arg as { queryKey: unknown }).queryKey));
      // The CORRECT key is the URL splat WITHOUT `.md` (matching pageByPathQuery), never the file path.
      expect(keys).toContain(JSON.stringify(pageByPathQuery("docs/guides/deploy-guide").queryKey));
      expect(keys).not.toContain(JSON.stringify(pageByPathQuery("docs/guides/deploy-guide.md").queryKey));
    });
  });

  it("a successful save invalidates the ['search'] namespace so stale full-text results don't linger (FIX 1)", async () => {
    const nextHash = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    const fetchSpy = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      if (init?.method === "PUT") return jsonResponse({ content_hash: nextHash, commit: null });
      return jsonResponse({ html: "", headings: [] });
    });
    vi.stubGlobal("fetch", fetchSpy);
    const { view, queryClient } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
    });
    const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries");

    await appendToEditor(view, "more.\n");
    const save = await waitFor(() => {
      const btn = view.container.querySelector<HTMLButtonElement>("[data-pb-save]")!;
      expect(btn.disabled).toBe(false);
      return btn;
    });
    fireEvent.click(save);

    await waitFor(() => {
      const keys = invalidateSpy.mock.calls.map(([arg]) => JSON.stringify((arg as { queryKey: unknown }).queryKey));
      // Full-text results go stale on any content edit — the whole ['search'] namespace is invalidated.
      expect(keys).toContain(JSON.stringify(["search"]));
    });
  });

  it("a successful save resets dirty (Save disables, no redundant PUT) until the buffer is edited again", async () => {
    const nextHash = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    const fetchSpy = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input.toString();
      if (init?.method === "PUT") return jsonResponse({ content_hash: nextHash, commit: null });
      // The save invalidates treeQuery + pageByPathQuery → both refetch; return valid bodies so the
      // re-render (Shell sidebar + the editor's own by-path query) doesn't crash on a garbage payload.
      if (url.includes("/api/v1/tree")) return jsonResponse(emptyTree);
      if (url.includes("/api/v1/pages/by-path/")) return jsonResponse(pageResponse("/docs/guides/deploy-guide"));
      return jsonResponse({ html: "", headings: [] });
    });
    vi.stubGlobal("fetch", fetchSpy);
    const { view } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
    });

    const dom = await waitFor(() => {
      const editor = view.container.querySelector<HTMLElement>("[data-pb-codemirror] .cm-editor");
      expect(editor).not.toBeNull();
      return editor!;
    });
    const cm = EditorView.findFromDOM(dom)!;
    await act(async () => {
      cm.dispatch({ changes: { from: cm.state.doc.length, insert: "more.\n" } });
    });

    const save = await waitFor(() => {
      const btn = view.container.querySelector<HTMLButtonElement>("[data-pb-save]")!;
      expect(btn.disabled).toBe(false);
      return btn;
    });
    fireEvent.click(save);

    // After the 200 the dirty baseline advances to the saved buffer → Save re-disables (a disabled
    // button can't be re-clicked, so no redundant PUT for the already-saved buffer).
    await waitFor(() => expect(view.container.querySelector<HTMLButtonElement>("[data-pb-save]")?.disabled).toBe(true));
    expect(fetchSpy.mock.calls.filter(([, init]) => (init as RequestInit | undefined)?.method === "PUT").length).toBe(1);

    // A new edit re-enables Save (the buffer now differs from the freshly-saved baseline).
    await act(async () => {
      cm.dispatch({ changes: { from: cm.state.doc.length, insert: "again.\n" } });
    });
    await waitFor(() => expect(view.container.querySelector<HTMLButtonElement>("[data-pb-save]")?.disabled).toBe(false));
  });

  it("a 202 degrade-to-proposal does NOT advance the saved baseline (Save stays enabled) and shows a non-\"Saved\" notice", async () => {
    // P5: a PUT that degrades to a proposal (202) is NOT an applied write — the editor must stay dirty (these
    // bytes aren't on disk) and surface a proposal notice, never "Saved". (Latent for the cookie-auth SPA, but the
    // `degraded` result kind has to be handled.) The PUT returns the 202 degraded body; everything else is benign.
    const fetchSpy = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      if (init?.method === "PUT") {
        return jsonResponse({ degraded: true, proposal_id: "0198abc", status: "PENDING", unified_diff: "--- a\n+++ b\n@@ -1 +1 @@\n" }, 202);
      }
      return jsonResponse({ html: "", headings: [] });
    });
    vi.stubGlobal("fetch", fetchSpy);
    const { view } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
    });

    await appendToEditor(view, "more.\n");
    const save = await waitFor(() => {
      const btn = view.container.querySelector<HTMLButtonElement>("[data-pb-save]")!;
      expect(btn.disabled).toBe(false);
      return btn;
    });
    fireEvent.click(save);

    // The proposal notice surfaces…
    await waitFor(() => expect(view.container.querySelector("[data-pb-editor-notice]")?.textContent).toContain("proposal"));
    const notice = view.container.querySelector("[data-pb-editor-notice]")!;
    expect(notice.textContent).not.toContain("Saved");
    // …and the baseline never advanced: the buffer is still dirty, so Save stays enabled.
    expect(view.container.querySelector<HTMLButtonElement>("[data-pb-save]")?.disabled).toBe(false);
  });

  it("a save that 503s tells the truth about WHICH 503: a transient fault says retry, a downed root does not", async () => {
    // "Couldn't save (transient) — please retry." is right for a `content_unreadable` blip and a LIE for
    // `root_unavailable`: that one lasts until an operator restores the path and restarts, so the retry advice would
    // loop the author against a disk that is not coming back. The outage envelope's message names the remedy instead.
    const save503 = async (envelope: unknown) => {
      vi.stubGlobal(
        "fetch",
        vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => (init?.method === "PUT" ? jsonResponse(envelope, 503) : jsonResponse({ html: "", headings: [] }))),
      );
      const { view } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
        qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
      });
      await appendToEditor(view, "more.\n");
      const button = await waitFor(() => {
        const btn = view.container.querySelector<HTMLButtonElement>("[data-pb-save]")!;
        expect(btn.disabled).toBe(false);
        return btn;
      });
      fireEvent.click(button);
      const notice = await waitFor(() => {
        const found = view.container.querySelector("[data-pb-editor-notice]");
        expect(found).not.toBeNull();
        return found!;
      });
      return { notice, view };
    };

    const outage = await save503({ error: { code: "root_unavailable", message: "the primary root is not serving; an operator must restore it" } });
    expect(outage.notice.textContent).toContain("an operator must restore it");
    expect(outage.notice.textContent).not.toContain("retry");
    outage.view.unmount();
    vi.unstubAllGlobals();

    const transient = await save503({ error: { code: "content_unreadable", message: "the file could not be read" } });
    expect(transient.notice.textContent).toContain("please retry");
  });

  it("a non-UTF-8 page (markdown is a lossy U+FFFD decode) disables Save and shows the byte-fidelity banner", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse({ html: "", headings: [] })));
    // A page whose on-disk bytes weren't valid UTF-8: the read path decoded them lossily (the U+FFFD
    // replacement char) into `markdown`, so sha256(utf8(markdown)) can't match the bytes' content_hash.
    const corrupt = pageResponse("/docs/guides/deploy-guide");
    corrupt.markdown = "# Deploy Guide\n\nbad byte: � here.\n"; // content_hash still the BUFFER's → mismatch
    const { view } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, corrupt);
    });

    // The page is still readable (editor mounts, buffer seeded) — only Save is blocked.
    await waitFor(() => expect(view.container.querySelector("[data-pb-uneditable]")).not.toBeNull());
    expect(view.container.querySelector("[data-pb-codemirror]")?.textContent).toContain("# Deploy Guide");
    expect(view.container.querySelector<HTMLButtonElement>("[data-pb-save]")?.disabled).toBe(true);
  });

  it("a valid UTF-8 page (hash matches the markdown) shows NO banner and leaves Save enabled once dirty (no false positive)", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse({ html: "", headings: [] })));
    // pageResponse carries content_hash === sha256(utf8(BUFFER)) — the guard must NOT trip on a normal page.
    const { view } = renderEditorAt("/docs/guides/deploy-guide?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse("/docs/guides/deploy-guide"));
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-editor]")).not.toBeNull());
    // No banner, ever (let the async digest settle by also asserting Save enables after an edit).
    expect(view.container.querySelector("[data-pb-uneditable]")).toBeNull();
    await appendToEditor(view, "more.\n");
    await waitFor(() => expect(view.container.querySelector<HTMLButtonElement>("[data-pb-save]")?.disabled).toBe(false));
    expect(view.container.querySelector("[data-pb-uneditable]")).toBeNull();
  });

  it("replaces a non-ASCII alias with the canonical page URL while editing", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse({ html: "", headings: [] })));
    const canonical = "/docs/caf%C3%A9/menu";
    const { history, view } = renderEditorAt("/docs/ancien-caf%C3%A9?mode=edit", (qc) => {
      qc.setQueryData(pageByPathQuery("docs/ancien-café").queryKey, pageResponse(canonical));
      qc.setQueryData(pageByPathQuery("docs/café/menu").queryKey, pageResponse(canonical));
    });
    await waitFor(() => expect(view.container.querySelector("[data-pb-editor]")).not.toBeNull());
    await waitFor(() => expect(history.location.href).toBe(canonical + "?mode=edit"));
  });

  it("an alias edit URL canonicalizes the path while preserving ?mode=edit", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse({ html: "", headings: [] })));
    const canonical = "/docs/guides/deploy-guide";
    const { history } = renderEditorAt("/docs/old/deployment?mode=edit", (qc) => {
      // The alias by-path response IS the canonical page (its `url` differs from the address).
      qc.setQueryData(pageByPathQuery("docs/old/deployment").queryKey, pageResponse(canonical));
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, pageResponse(canonical));
    });

    // The read-side canonical redirect runs for ?mode=edit too (the editor lives under it); the
    // replace carries window.location.search, so ?mode=edit survives the path canonicalization.
    await waitFor(() => {
      expect(history.location.pathname).toBe(canonical);
      expect(history.location.search).toContain("mode=edit");
    });
  });
});
