import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { pageByPathQuery, pageHtmlQuery, sessionQuery, treeQuery } from "../api/queries";
import type { PageHtmlResponse, PageResponse, TreeResponse } from "../api/types";
import { PAGE_TEMPLATES } from "../lib/pageTemplates";
import { createAppRouter } from "../router";
import { emptyDiscussionList } from "./pageDiscussionFixture";

const MEETING_BODY = PAGE_TEMPLATES.find((t) => t.id === "meeting")!.body;

const emptyTree: TreeResponse = { roots: [{ root: "docs", available: true, editable: true, primary: true, tree: { type: "folder", name: "", title: null, description: null, path: "", url: "/docs", page_count: 0, children: [] } }] };

/**
 * W6 new-page creation (D-2 acceptance #4). `POST /api/v1/pages` returns the minted id + the
 * server-authoritative canonical url; the client navigates DIRECTLY to that url (no tree re-resolve, no
 * client slug derivation). A 409 page_exists surfaces the server `path`.
 */

const NEW_ID = "01900000-0000-7000-8000-000000000001";
const NEW_URL = "/docs/guides/my-new-page";
const HASH = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
}

function pageResponse(): PageResponse {
  return {
    id: NEW_ID,
    root: "docs",
    path: "guides/my-new-page.md",
    slug: "my-new-page",
    url: NEW_URL,
    title: "My New Page",
    markdown: "# My New Page\n",
    frontmatter: {},
    content_hash: HASH,
    id_materialized: true,
    commit: null,
    citation: { page_id: NEW_ID, heading_id: null, path: "guides/my-new-page.md", content_hash: HASH, commit: null, uri: `plainbase://${NEW_ID}@${HASH}` },
  };
}

function htmlResponse(): PageHtmlResponse {
  return {
    id: NEW_ID,
    root: "docs",
    path: "guides/my-new-page.md",
    slug: "my-new-page",
    url: NEW_URL,
    title: "My New Page",
    html: '<h1 id="t">My New Page</h1>',
    content_hash: HASH,
    commit: null,
    headings: [{ id: "t", level: 1, text: "My New Page" }],
    citation: { page_id: NEW_ID, heading_id: null, path: "guides/my-new-page.md", content_hash: HASH, commit: null, uri: `plainbase://${NEW_ID}@${HASH}` },
  };
}

function renderNew(createResponse: Response, prime: (qc: QueryClient) => void = () => {}) {
  // Route the destination page reads to VALID responses: after a successful create the editor invalidates
  // and navigates to the new page, whose refetch would otherwise hit the generic `{html,headings}` stub,
  // error, and unmount — with the async-CSRF create hop that error-unmount's React work can land after
  // jsdom teardown ("window is not defined"). Non-page reads (preview/tree) keep the benign stub.
  const fetchSpy = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST") return createResponse.clone();
    const url = typeof input === "string" ? input : input.toString();
    if (url === `/api/v1/pages/${NEW_ID}/discussions?root=docs&limit=200`) return jsonResponse(emptyDiscussionList);
    if (url.includes("/pages/by-path/")) return jsonResponse(pageResponse());
    if (new URL(url, "http://x").pathname.endsWith("/html")) return jsonResponse(htmlResponse());
    if (url.includes(`/pages/${NEW_ID}`)) return jsonResponse(pageResponse());
    // A create success invalidates the tree (Sidebar) — serve a valid empty tree so the refetch can't crash it.
    if (url.endsWith("/api/v1/tree")) return jsonResponse(emptyTree);
    return jsonResponse({ html: "", headings: [] });
  });
  vi.stubGlobal("fetch", fetchSpy);

  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  queryClient.setQueryData(treeQuery.queryKey, emptyTree);
  queryClient.setQueryData(sessionQuery.queryKey, { authenticated: false, username: null, csrf_token: null, auth_mode: "off" });
  prime(queryClient);
  const history = createMemoryHistory({ initialEntries: ["/new"] });
  const router = createAppRouter(queryClient, history);
  const view = render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  return { view, history, fetchSpy };
}

function submitCreate(view: ReturnType<typeof render>) {
  const title = view.container.querySelector<HTMLInputElement>("[data-pb-new-title]")!;
  fireEvent.change(title, { target: { value: "My New Page" } });
  fireEvent.click(view.container.querySelector<HTMLButtonElement>("[data-pb-new-create]")!);
}

afterEach(() => vi.unstubAllGlobals());

describe("W6 new-page creation", () => {
  it("opens direct creation as a labelled dialog with collapsed options and no body field", async () => {
    const { view } = renderNew(jsonResponse({ id: NEW_ID, url: NEW_URL, content_hash: HASH, commit: null }, 201));
    await waitFor(() => expect(view.getByRole("dialog", { name: "New page" })).toBeTruthy());
    expect(view.container.querySelector("[data-pb-new-body]")).toBeNull();
    expect(view.container.querySelector("details")?.open).toBe(false);
    expect(view.getAllByRole("radio").map((radio) => radio.getAttribute("value"))).toEqual(["blank", "howto", "reference", "meeting"]);
    fireEvent.click(view.getByRole("button", { name: "Edit URL" }));
    expect(view.container.querySelector("details")?.open).toBe(true);
    expect(document.activeElement).toBe(view.container.querySelector("[data-pb-new-slug]"));
  });

  it.each(PAGE_TEMPLATES)("the $label card submits its exact scaffold then opens the server-selected editor", async (template) => {
    const { view, fetchSpy, history } = renderNew(jsonResponse({ id: NEW_ID, url: NEW_URL, content_hash: HASH, commit: null }, 201));
    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    fireEvent.click(view.getByRole("radio", { name: new RegExp(`^${template.label}`) }));
    submitCreate(view);
    await waitFor(() => expect(new URLSearchParams(history.location.search).get("mode")).toBe("edit"));
    expect(history.location.pathname).toBe(NEW_URL);
    const post = fetchSpy.mock.calls.find(([, init]) => init?.method === "POST")!;
    const payload = JSON.parse(post[1]!.body as string);
    expect(payload.body).toBe(template.body || undefined);
    expect(payload.type).toBe("Reference");
  });

  it("creating a page POSTs /api/v1/pages and navigates directly to the server-returned url", async () => {
    const { view, history } = renderNew(jsonResponse({ id: NEW_ID, url: NEW_URL, content_hash: HASH, commit: null }, 201), (qc) => {
      // Prime the destination so the post-navigation read renders without a live fetch.
      qc.setQueryData(pageByPathQuery("docs/guides/my-new-page").queryKey, pageResponse());
      qc.setQueryData(pageHtmlQuery(NEW_ID, "docs").queryKey, htmlResponse());
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    submitCreate(view);

    // The navigation target is the SERVER url, verbatim — not a client-derived slug.
    await waitFor(() => expect(history.location.pathname).toBe(NEW_URL));
  });

  it("a created-but-unindexed 201 shows the warning and does NOT navigate into a maybe-404 route (FIX 3)", async () => {
    const { view, history } = renderNew(
      jsonResponse(
        { id: NEW_ID, url: NEW_URL, content_hash: HASH, commit: null, warning: { code: "written_but_unindexed", message: "Created, but not yet indexed." } },
        201,
      ),
    );

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    submitCreate(view);

    // The warning is surfaced…
    const notice = await waitFor(() => {
      const el = view.container.querySelector("[data-pb-create-notice]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(notice.textContent).toContain("not yet indexed");
    expect(view.getByRole("button", { name: "Create page" }).hasAttribute("disabled")).toBe(true);
    // …and the flow stays on /new rather than silently landing on a possibly-unresolvable route.
    expect(history.location.pathname).toBe("/new");
  });

  it("a 202 degrade-to-proposal is treated as degraded — surfaces a notice, does NOT navigate", async () => {
    // POST /api/v1/pages can 202-degrade (an agent CREATE outside agentDirectCommit.globs is filed as a
    // proposal, not applied). It MUST be treated as `degraded`, never `created` — there is no page to land on.
    const { view, history } = renderNew(
      jsonResponse(
        { degraded: true, proposal_id: "01900000-0000-7000-8000-0000000000aa", status: "PENDING", unified_diff: "--- /dev/null\n+++ b\n" },
        202,
      ),
    );

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    submitCreate(view);

    // A proposal notice is surfaced…
    const notice = await waitFor(() => {
      const el = view.container.querySelector("[data-pb-create-notice]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(notice.textContent).toContain("proposal");
    expect(view.getByRole("button", { name: "Create page" }).hasAttribute("disabled")).toBe(true);
    // …and the flow stays on /new (no navigation to a page that was never applied).
    expect(history.location.pathname).toBe("/new");
  });

  it("a fetch rejection (offline) shows a save-failed notice instead of a silent error (FIX 4)", async () => {
    const fetchSpy = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      if (init?.method === "POST") throw new TypeError("Failed to fetch");
      return jsonResponse({ html: "", headings: [] });
    });
    vi.stubGlobal("fetch", fetchSpy);
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    queryClient.setQueryData(treeQuery.queryKey, emptyTree);
    queryClient.setQueryData(sessionQuery.queryKey, { authenticated: false, username: null, csrf_token: null, auth_mode: "off" });
    const history = createMemoryHistory({ initialEntries: ["/new"] });
    const router = createAppRouter(queryClient, history);
    const view = render(
      <QueryClientProvider client={queryClient}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    submitCreate(view);

    // The thrown fetch becomes a typed error result (not an unhandled rejection) — the form shows it.
    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")?.textContent).toContain("Couldn't reach the server"));
    // The form is still usable (the create button re-enables).
    expect(view.container.querySelector<HTMLButtonElement>("[data-pb-new-create]")?.disabled).toBe(false);
  });

  it("the new-section checkbox POSTs slug:index with the folder field as the section path", async () => {
    const SECTION_URL = "/docs/runbooks/index";
    const { view, fetchSpy } = renderNew(
      jsonResponse({ id: NEW_ID, url: SECTION_URL, content_hash: HASH, commit: null }, 201),
      (qc) => {
        // Prime the destination (the index page's own url canonicalizes to /docs/runbooks) so the
        // post-create navigation renders without a live fetch.
        qc.setQueryData(pageByPathQuery("docs/runbooks/index").queryKey, pageResponse());
        qc.setQueryData(pageHtmlQuery(NEW_ID, "docs").queryKey, htmlResponse());
      },
    );

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    fireEvent.click(view.container.querySelector<HTMLInputElement>("[data-pb-new-section]")!);
    fireEvent.change(view.getByRole("combobox", { name: "Folder" }), { target: { value: JSON.stringify(["custom"]) } });
    fireEvent.change(view.getByRole("textbox", { name: "Custom folder path" }), { target: { value: "runbooks" } });
    fireEvent.change(view.container.querySelector<HTMLInputElement>("[data-pb-new-title]")!, { target: { value: "Runbooks" } });
    fireEvent.click(view.container.querySelector<HTMLButtonElement>("[data-pb-new-create]")!);

    // The load-bearing fact: the create POSTs a section request — slug "index", folder = the section path.
    const post = await waitFor(() => {
      const call = fetchSpy.mock.calls.find(([, init]) => init?.method === "POST");
      expect(call).not.toBeUndefined();
      return call!;
    });
    expect(JSON.parse(post[1]!.body as string)).toEqual({ root: "docs", folder: "runbooks", title: "Runbooks", slug: "index" });
  });

  it("a create started from an EXTRA root's URL lands in THAT root, never silently in the primary root", async () => {
    // The root has to survive the whole chain: the docs URL the reader is on → the "New" link's `?root=` →
    // the POST body. (The wire now REQUIRES `root`, so a lost one is a 400 rather than a silent write into
    // the wrong tree — but a 400 on every extra-root create would be its own outage, so the chain is pinned.)
    const EXTRA_ID = "01900000-0000-7000-8000-0000000000ee";
    const EXTRA_URL = "/extra/notes/rollback";
    const extraPage: PageResponse = {
      ...pageResponse(),
      id: EXTRA_ID,
      root: "extra",
      path: "notes/rollback.md",
      slug: "rollback",
      url: EXTRA_URL,
      title: "Rollback",
    };
    const extraHtml: PageHtmlResponse = { ...htmlResponse(), id: EXTRA_ID, root: "extra", path: "notes/rollback.md", url: EXTRA_URL };
    const twoRoots: TreeResponse = {
      roots: [
        ...emptyTree.roots,
        {
          root: "extra",
          available: true,
          editable: true,
          primary: false,
          tree: { type: "folder", name: "", title: null, description: null, path: "", url: "/extra", page_count: 1, children: [] },
        },
      ],
    };

    const fetchSpy = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      if (init?.method === "POST") return jsonResponse({ id: NEW_ID, url: "/extra/notes/fresh", content_hash: HASH, commit: null }, 201);
      const url = typeof input === "string" ? input : input.toString();
      if (url.endsWith("/api/v1/tree")) return jsonResponse(twoRoots);
      if (url === `/api/v1/pages/${EXTRA_ID}/discussions?root=extra&limit=200`) return jsonResponse(emptyDiscussionList);
      if (url.includes("/pages/by-path/")) return jsonResponse(extraPage);
      if (new URL(url, "http://x").pathname.endsWith("/html")) return jsonResponse(extraHtml);
      return jsonResponse({ html: "", headings: [] });
    });
    vi.stubGlobal("fetch", fetchSpy);

    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    queryClient.setQueryData(treeQuery.queryKey, twoRoots);
    queryClient.setQueryData(sessionQuery.queryKey, { authenticated: false, username: null, csrf_token: null, auth_mode: "off" });
    queryClient.setQueryData(pageByPathQuery("extra/notes/rollback").queryKey, extraPage);
    queryClient.setQueryData(pageHtmlQuery(EXTRA_ID, "extra").queryKey, extraHtml);
    const history = createMemoryHistory({ initialEntries: [EXTRA_URL] });
    const router = createAppRouter(queryClient, history);
    const view = render(
      <QueryClientProvider client={queryClient}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );

    // The reader is inside `extra`, and hits "New" in the header.
    const newLink = await waitFor(() => {
      const el = view.container.querySelector<HTMLAnchorElement>("[data-pb-new-page]");
      expect(el).not.toBeNull();
      return el!;
    });
    fireEvent.click(newLink);

    await waitFor(() => expect(view.getByRole("dialog", { name: "New page" })).toBeTruthy());
    expect(history.location.pathname).toBe(EXTRA_URL);
    expect(view.container.querySelector<HTMLInputElement>("[data-pb-new-custom-folder]")!.value).toBe("notes");

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    submitCreate(view);

    const post = await waitFor(() => {
      const call = fetchSpy.mock.calls.find(([, init]) => init?.method === "POST");
      expect(call).not.toBeUndefined();
      return call!;
    });
    expect(JSON.parse(post[1]!.body as string).root).toBe("extra");
  });

  it("a create started OUTSIDE any root's URL space uses the primary wire entry", async () => {
    const { view, fetchSpy } = renderNew(jsonResponse({ id: NEW_ID, url: NEW_URL, content_hash: HASH, commit: null }, 201), (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/my-new-page").queryKey, pageResponse());
      qc.setQueryData(pageHtmlQuery(NEW_ID, "docs").queryKey, htmlResponse());
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    submitCreate(view);

    const post = await waitFor(() => {
      const call = fetchSpy.mock.calls.find(([, init]) => init?.method === "POST");
      expect(call).not.toBeUndefined();
      return call!;
    });
    // `/new` reached with no `?root=` (the header link off the docs routes). The server used to read an
    // An omitted root used to fall into a reserved-name default. The request now names the loaded primary.
    const primaryRoot = emptyTree.roots.find((entry) => entry.primary)?.root;
    expect(JSON.parse(post[1]!.body as string).root).toBe(primaryRoot);
  });

  it("the new-section checkbox with a blank folder leaves Create disabled and does NOT POST", async () => {
    const { view, fetchSpy } = renderNew(jsonResponse({ id: NEW_ID, url: NEW_URL, content_hash: HASH, commit: null }, 201));

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    fireEvent.change(view.container.querySelector<HTMLInputElement>("[data-pb-new-title]")!, { target: { value: "Runbooks" } });
    fireEvent.click(view.container.querySelector<HTMLInputElement>("[data-pb-new-section]")!);

    // A section needs a path: Create is disabled and a click never POSTs.
    const create = view.container.querySelector<HTMLButtonElement>("[data-pb-new-create]")!;
    expect(create.disabled).toBe(true);
    fireEvent.click(create);
    expect(fetchSpy.mock.calls.some(([, init]) => init?.method === "POST")).toBe(false);
  });

  it("renders the advisory slug/path preview in non-section mode (labelled approximate)", async () => {
    const { view } = renderNew(jsonResponse({ id: NEW_ID, url: NEW_URL, content_hash: HASH, commit: null }, 201));

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    // No title/slug yet → no preview element (no lonely page.md on an empty form).
    expect(view.container.querySelector("[data-pb-new-preview]")).toBeNull();

    fireEvent.change(view.container.querySelector<HTMLInputElement>("[data-pb-new-title]")!, { target: { value: "My New Page" } });

    const preview = view.container.querySelector("[data-pb-new-preview]");
    expect(preview).not.toBeNull();
    expect(preview!.textContent).toContain("≈");
    expect(preview!.textContent).toContain("/docs/");
    expect(preview!.textContent).toContain("my-new-page");
  });

  it("forwards the typed slug VERBATIM (case-preserving) — the server is the slug authority", async () => {
    const { view, fetchSpy } = renderNew(jsonResponse({ id: NEW_ID, url: NEW_URL, content_hash: HASH, commit: null }, 201), (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/my-new-page").queryKey, pageResponse());
      qc.setQueryData(pageHtmlQuery(NEW_ID, "docs").queryKey, htmlResponse());
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    fireEvent.change(view.container.querySelector<HTMLInputElement>("[data-pb-new-title]")!, { target: { value: "My New Page" } });
    fireEvent.change(view.container.querySelector<HTMLInputElement>("[data-pb-new-slug]")!, { target: { value: "My Page" } });
    // The preview lowercases (advisory)…
    expect(view.container.querySelector("[data-pb-new-preview]")!.textContent).toContain("/docs/my-page");
    fireEvent.click(view.container.querySelector<HTMLButtonElement>("[data-pb-new-create]")!);

    // …but the POST carries the raw user slug, case preserved — the client never derives a slug.
    const post = await waitFor(() => {
      const call = fetchSpy.mock.calls.find(([, init]) => init?.method === "POST");
      expect(call).not.toBeUndefined();
      return call!;
    });
    expect(JSON.parse(post[1]!.body as string).slug).toBe("My Page");
  });

  it("a trailing-slash folder is normalized once — preview shows a single slash AND the POST strips it (regression)", async () => {
    const { view, fetchSpy } = renderNew(jsonResponse({ id: NEW_ID, url: NEW_URL, content_hash: HASH, commit: null }, 201), (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/my-new-page").queryKey, pageResponse());
      qc.setQueryData(pageHtmlQuery(NEW_ID, "docs").queryKey, htmlResponse());
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    fireEvent.change(view.getByRole("combobox", { name: "Folder" }), { target: { value: JSON.stringify(["custom"]) } });
    fireEvent.change(view.getByRole("textbox", { name: "Custom folder path" }), { target: { value: "guides/" } });
    fireEvent.change(view.container.querySelector<HTMLInputElement>("[data-pb-new-title]")!, { target: { value: "My New Page" } });

    // (a) The advisory preview reflects the normalized folder — a single slash, never `guides//`.
    const preview = view.container.querySelector("[data-pb-new-preview]")!;
    expect(preview.textContent).toContain("/docs/guides/my-new-page");
    expect(preview.textContent).not.toContain("guides//");

    fireEvent.click(view.container.querySelector<HTMLButtonElement>("[data-pb-new-create]")!);

    // (b) The POST submits the trailing slash STRIPPED — preview and submit agree, so the server
    // accepts the path the preview promised (`TreePath::of("guides/")` would otherwise reject).
    const post = await waitFor(() => {
      const call = fetchSpy.mock.calls.find(([, init]) => init?.method === "POST");
      expect(call).not.toBeUndefined();
      return call!;
    });
    expect(JSON.parse(post[1]!.body as string).folder).toBe("guides");
  });

  it("section mode hides the slug input and previews the folder address", async () => {
    const { view } = renderNew(jsonResponse({ id: NEW_ID, url: NEW_URL, content_hash: HASH, commit: null }, 201));

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    fireEvent.change(view.container.querySelector<HTMLInputElement>("[data-pb-new-title]")!, { target: { value: "My New Page" } });
    expect(view.container.querySelector("[data-pb-new-slug]")).not.toBeNull();

    fireEvent.click(view.container.querySelector<HTMLInputElement>("[data-pb-new-section]")!);
    expect(view.container.querySelector("[data-pb-new-slug]")).toBeNull();
    expect(view.container.querySelector("[data-pb-new-preview]")!.textContent).toBe("≈ /docs");
  });

  it("a default (Blank) create opts into Reference and omits the body field entirely", async () => {
    const { view, fetchSpy } = renderNew(jsonResponse({ id: NEW_ID, url: NEW_URL, content_hash: HASH, commit: null }, 201), (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/my-new-page").queryKey, pageResponse());
      qc.setQueryData(pageHtmlQuery(NEW_ID, "docs").queryKey, htmlResponse());
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    submitCreate(view);

    const post = await waitFor(() => {
      const call = fetchSpy.mock.calls.find(([, init]) => init?.method === "POST");
      expect(call).not.toBeUndefined();
      return call!;
    });
    const payload = JSON.parse(post[1]!.body as string);
    expect("body" in payload).toBe(false);
    expect(payload.type).toBe("Reference");
  });

  it("selecting a template POSTs its unchanged scaffold without adding a body input", async () => {
    const { view, fetchSpy } = renderNew(jsonResponse({ id: NEW_ID, url: NEW_URL, content_hash: HASH, commit: null }, 201), (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/my-new-page").queryKey, pageResponse());
      qc.setQueryData(pageHtmlQuery(NEW_ID, "docs").queryKey, htmlResponse());
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    fireEvent.change(view.container.querySelector<HTMLInputElement>("[data-pb-new-title]")!, { target: { value: "My New Page" } });
    fireEvent.click(view.getByRole("radio", { name: /^Meeting notes/ }));

    expect(view.container.querySelector("[data-pb-new-body]")).toBeNull();

    fireEvent.click(view.container.querySelector<HTMLButtonElement>("[data-pb-new-create]")!);
    const post = await waitFor(() => {
      const call = fetchSpy.mock.calls.find(([, init]) => init?.method === "POST");
      expect(call).not.toBeUndefined();
      return call!;
    });
    expect(JSON.parse(post[1]!.body as string).body).toBe(MEETING_BODY);
  });

  it("a template body flows to the POST even in section mode (no special-casing)", async () => {
    const SECTION_URL = "/docs/runbooks/index";
    const { view, fetchSpy } = renderNew(jsonResponse({ id: NEW_ID, url: SECTION_URL, content_hash: HASH, commit: null }, 201), (qc) => {
      qc.setQueryData(pageByPathQuery("docs/runbooks/index").queryKey, pageResponse());
      qc.setQueryData(pageHtmlQuery(NEW_ID, "docs").queryKey, htmlResponse());
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    fireEvent.click(view.container.querySelector<HTMLInputElement>("[data-pb-new-section]")!);
    fireEvent.change(view.getByRole("combobox", { name: "Folder" }), { target: { value: JSON.stringify(["custom"]) } });
    fireEvent.change(view.getByRole("textbox", { name: "Custom folder path" }), { target: { value: "runbooks" } });
    fireEvent.change(view.container.querySelector<HTMLInputElement>("[data-pb-new-title]")!, { target: { value: "Runbooks" } });
    fireEvent.click(view.getByRole("radio", { name: /^Meeting notes/ }));
    fireEvent.click(view.container.querySelector<HTMLButtonElement>("[data-pb-new-create]")!);

    const post = await waitFor(() => {
      const call = fetchSpy.mock.calls.find(([, init]) => init?.method === "POST");
      expect(call).not.toBeUndefined();
      return call!;
    });
    const parsed = JSON.parse(post[1]!.body as string);
    expect(parsed.slug).toBe("index");
    expect(parsed.body).toBe(MEETING_BODY);
    expect(parsed).not.toHaveProperty("type");
  });

  it("switching back to Blank removes the template body from the request", async () => {
    const { view, fetchSpy } = renderNew(jsonResponse({ error: { code: "bad_request", message: "retry" } }, 400));
    await waitFor(() => expect(view.getByRole("dialog", { name: "New page" })).toBeTruthy());
    fireEvent.click(view.getByRole("radio", { name: /^Meeting notes/ }));
    fireEvent.click(view.getByRole("radio", { name: /^Blank/ }));
    submitCreate(view);
    await waitFor(() => expect(fetchSpy.mock.calls.some(([, init]) => init?.method === "POST")).toBe(true));
    const post = fetchSpy.mock.calls.find(([, init]) => init?.method === "POST")!;
    expect(JSON.parse(post[1]!.body as string).body).toBeUndefined();
  });

  it("a create collision surfaces page_exists with the server path", async () => {
    const { view } = renderNew(jsonResponse({ error: { code: "page_exists", message: "A page already exists at guides/my-new-page.md", path: "guides/my-new-page.md" } }, 409));

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")).not.toBeNull());
    submitCreate(view);

    await waitFor(() => expect(view.container.querySelector("[data-pb-new-page-form]")?.textContent).toContain("guides/my-new-page.md"));
  });
});
