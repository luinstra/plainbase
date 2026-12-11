import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { pageByPathQuery, pageHtmlQuery, pageQuery, sessionQuery, treeQuery } from "../api/queries";
import type { PageHtmlResponse, PageResponse, TreeFolder, TreePage, TreeResponse } from "../api/types";
import { permalinkOf } from "../lib/permalink";
import { contentKey, folderByUrl } from "../lib/tree";
import { createAppRouter } from "../router";
import { primePageDiscussionLists, emptyDiscussionList } from "./pageDiscussionFixture";

/**
 * Folder landing views (ADR-0003): the by-path 404 fallthrough resolves the location
 * against the tree's folder `url`s — README-preference (`index` > `readme`) renders the
 * child page AT the folder URL, otherwise the generated listing in tree order; a page
 * owning the URL always shadows the folder. Queries are primed; by-path 404s come from a
 * stubbed fetch.
 */

const PAGE_ID = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const README_ID = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b01";
const INDEX_ID = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b02";
const LOSER_ID = "0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d99";
/** A HAND-BUILT id held by BOTH roots - the shape a copied corpus produces. Disjoint from the e2e
 *  fixture's ids on purpose (a unit row primes a cache; it never sees the corpus). */
const DUP_ID = "0197c2d1-9f3b-7a4e-8d6c-1b5a7e9c3f21";
const rootUrl = (root: string, suffix = "") => `${root === "docs" ? "/docs" : `/${root}`}${suffix}`;

function pageNode(id: string, path: string, title: string, url: string | null, updated: string | null = null): TreePage {
  const slug = path.slice(path.lastIndexOf("/") + 1).replace(/\.md$/, "");
  return { type: "page", id, title, slug, path, url, status: "active", updated };
}

function tree(guidesChildren: TreeFolder["children"]): TreeResponse {
  const pageCount = guidesChildren.filter((c) => c.type === "page").length;
  return {
    roots: [
      {
        root: "docs",
        available: true,
        editable: true,
        primary: true,
        tree: {
          type: "folder",
          name: "",
          title: null,
          description: null,
          path: "",
          url: "/docs",
          page_count: 0,
          children: [
            { type: "folder", name: "guides", title: "Guides", description: null, path: "guides", url: "/docs/guides", page_count: pageCount, children: guidesChildren },
          ],
        },
      },
    ],
  };
}

function folderNode(name: string, url: string | null, children: TreeFolder["children"] = []): TreeFolder {
  return { type: "folder", name, title: null, description: null, path: name, url, page_count: children.length, children };
}

const CAFE_URL = "/docs/caf%C3%A9";
const MENU_URL = CAFE_URL + "/menu";

function cafeTree(withIndex = false): TreeResponse {
  const children = [pageNode(PAGE_ID, "café/menu.md", "menu", MENU_URL)];
  if (withIndex) children.push(pageNode(INDEX_ID, "café/index.md", "Café Home", CAFE_URL + "/index"));
  const data = tree([]);
  data.roots[0].tree.children = [{ ...folderNode("café", CAFE_URL, children), title: "café" }];
  return data;
}

function renderCafeMenu() {
  stubNotFound();
  return renderAt(MENU_URL, cafeTree(), (qc) => {
    qc.setQueryData(pageByPathQuery("docs/café/menu").queryKey, pageResponse(PAGE_ID, MENU_URL, "menu"));
    qc.setQueryData(pageHtmlQuery(PAGE_ID, "docs").queryKey, htmlResponse(PAGE_ID, "menu"));
  });
}

function htmlResponse(id: string, title: string, root = "docs"): PageHtmlResponse {
  return {
    id,
    root,
    path: "guides/x.md",
    slug: "x",
    url: null,
    title,
    html: `<h1 id="t">${title}</h1>`,
    content_hash: "h",
    commit: null,
    headings: [{ id: "t", level: 1, text: title }],
    citation: { page_id: id, heading_id: null, path: "guides/x.md", content_hash: "h", commit: null, uri: `plainbase://${id}@h` },
  };
}

function pageResponse(id: string, url: string | null, title: string, root = "docs"): PageResponse {
  return {
    id,
    root,
    path: "guides.md",
    slug: "guides",
    url,
    title,
    markdown: "# x",
    frontmatter: {},
    content_hash: "h",
    id_materialized: true,
    commit: null,
    citation: { page_id: id, heading_id: null, path: "guides.md", content_hash: "h", commit: null, uri: `plainbase://${id}@h` },
  };
}

/** Stubs fetch so any by-path lookup 404s — the server's answer for a folder URL. */
function stubNotFound() {
  const envelope = { error: { code: "page_not_found", message: "No page at that path" } };
  const spy = vi.fn(async (input: RequestInfo | URL) => {
    const url = new URL(String(input), "http://x");
    if (url.pathname.endsWith("/discussions") && url.pathname.startsWith("/api/v1/pages/") && url.searchParams.has("root")) return Response.json(emptyDiscussionList);
    return new Response(JSON.stringify(envelope), { status: 404, headers: { "content-type": "application/json" } });
  });
  vi.stubGlobal("fetch", spy);
  return spy;
}

/** Pass null tree data to leave the tree query for the stubbed fetch. */
function renderAt(initialPath: string, treeData: TreeResponse | null, prime: (qc: QueryClient) => void = () => {}) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  if (treeData) queryClient.setQueryData(treeQuery.queryKey, treeData);
  // Prime the Shell's session read (unauthenticated) so it serves from cache and the no-fetch assertions hold.
  queryClient.setQueryData(sessionQuery.queryKey, { authenticated: false, username: null, csrf_token: null, auth_mode: "off" });
  prime(queryClient);
  primePageDiscussionLists(queryClient);
  // The discussion priming synthesizes a tree for each primed root.
  if (!treeData) queryClient.removeQueries({ queryKey: treeQuery.queryKey, exact: true });
  const history = createMemoryHistory({ initialEntries: [initialPath] });
  const router = createAppRouter(queryClient, history);
  const view = render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  return { history, view };
}

afterEach(() => vi.unstubAllGlobals());

describe("contentKey", () => {
  it("matches decomposed and composed Unicode", () => {
    expect(contentKey("/docs/cafe\u0301")).toBe(contentKey(CAFE_URL));
  });

  it("matches a URL with or without a trailing slash", () => {
    expect(contentKey(CAFE_URL + "/")).toBe(contentKey(CAFE_URL));
  });

  it("accepts a malformed percent escape without throwing", () => {
    expect(() => contentKey("/docs/%E0%A4%A")).not.toThrow();
  });

  it("gives an encoded slash and its double-encoded spelling different folder lookup keys", () => {
    const data = tree([]);
    const keptRaw = folderNode("/", "/docs/%2F");
    const literalPercent = folderNode("%2F", "/docs/%252F");
    data.roots[0].tree.children = [keptRaw, literalPercent];
    expect(folderByUrl(data.roots, "/docs/%2F")?.folder).toBe(keptRaw);
    expect(folderByUrl(data.roots, "/docs/%252F")?.folder).toBe(literalPercent);
  });
});

describe("folder landing views (ADR-0003)", () => {
  it("shows and expands the café folder at its encoded URL after a by-path 404", async () => {
    stubNotFound();
    const { view } = renderAt(CAFE_URL, cafeTree());
    await waitFor(() => {
      expect({
        listing: view.container.querySelector("[data-pb-folder]") !== null,
        notFound: view.container.querySelector("[data-pb-not-found]") !== null,
        currentRow: view.container.querySelector("[data-pb-sidebar] [aria-current]")?.textContent,
        expanded: view.container.querySelector("[data-pb-sidebar] [data-pb-folder-toggle]")?.getAttribute("aria-expanded"),
      }).toEqual({ listing: true, notFound: false, currentRow: "café", expanded: "true" });
    });
  });

  it("redirects the café index page to its folder URL", async () => {
    stubNotFound();
    const indexUrl = CAFE_URL + "/index";
    const { history, view } = renderAt(indexUrl, cafeTree(true), (qc) => {
      qc.setQueryData(pageByPathQuery("docs/café/index").queryKey, pageResponse(INDEX_ID, indexUrl, "Café Home"));
      qc.setQueryData(pageHtmlQuery(INDEX_ID, "docs").queryKey, htmlResponse(INDEX_ID, "Café Home"));
      qc.setQueryData(pageQuery(INDEX_ID, "docs").queryKey, pageResponse(INDEX_ID, null, "Café Home"));
    });
    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain("Café Home"));
    await waitFor(() => expect(history.location.pathname).toBe(CAFE_URL));
  });

  it("marks menu current and expands its café folder in the sidebar", async () => {
    const { view } = renderCafeMenu();
    await waitFor(() => {
      expect({
        currentRow: view.container.querySelector("[data-pb-sidebar] [aria-current]")?.textContent,
        expanded: view.container.querySelector("[data-pb-sidebar] [data-pb-folder-toggle]")?.getAttribute("aria-expanded"),
      }).toEqual({ currentRow: "menu", expanded: "true" });
    });
  });

  it("enables New on the canonical café menu page", async () => {
    const { view } = renderCafeMenu();
    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain("menu"));
    await waitFor(() => {
      const action = view.container.querySelector("[data-pb-new-page]");
      expect({ tag: action?.tagName, disabled: action?.hasAttribute("disabled") }).toEqual({ tag: "A", disabled: false });
    });
  });

  it.each([
    { name: "%41", url: "/docs/%2541", otherFolders: [folderNode("A", "/docs/A")] },
    { name: "100%", url: "/docs/100%25", otherFolders: [] },
  ])("shows the $name folder when its URL contains an encoded percent", async ({ name, url, otherFolders }) => {
    stubNotFound();
    const data = tree([]);
    data.roots[0].tree.children = [...otherFolders, folderNode(name, url)];
    const { history, view } = renderAt(url, data);
    await waitFor(() => expect(view.container.querySelector("[data-pb-folder] h1")?.textContent).toBe(name));
    expect(history.location.pathname).toBe(url);
  });

  it("keeps an encoded slash from opening or highlighting a page across segments", async () => {
    stubNotFound();
    const data = tree([]);
    data.roots[0].tree.children = [pageNode(PAGE_ID, "a/b.md", "b", "/docs/a/b")];
    const { view } = renderAt("/docs/a%2Fb", data, (qc) => {
      qc.setQueryData(pageByPathQuery("docs/a/b").queryKey, pageResponse(PAGE_ID, "/docs/a/b", "b"));
      qc.setQueryData(pageHtmlQuery(PAGE_ID, "docs").queryKey, htmlResponse(PAGE_ID, "b"));
    });
    await waitFor(() => expect(view.container.querySelector("[data-pb-not-found]")).not.toBeNull());
    expect(view.container.querySelector("[data-pb-sidebar] [data-pb-nav-item] a")?.getAttribute("href")).toBe("/docs/a/b");
    expect(view.container.querySelector("[data-pb-sidebar] [aria-current]")).toBeNull();
  });

  it.each([
    { name: "redirects an alias to the index URL of a page-shadowed folder",
      address: "/docs/old-foo", indexUrl: "/docs/foo/index", expected: "/docs/foo/index" },
    { name: "keeps the index visible at its own URL in a page-shadowed folder",
      address: "/docs/foo/index", indexUrl: "/docs/foo/index", expected: "/docs/foo/index" },
    { name: "redirects an alias to the index permalink when both URLs are null",
      address: "/docs/old-foo", indexUrl: null, expected: permalinkOf("docs", INDEX_ID) },
  ])("$name", async ({ address, indexUrl, expected }) => {
    stubNotFound();
    const landing = pageNode(INDEX_ID, "foo/index.md", "Foo Index", indexUrl);
    const data = tree([]);
    data.roots[0].tree.children = [
      pageNode(PAGE_ID, "foo.md", "Foo", "/docs/foo"),
      folderNode("foo", null, [landing]),
    ];
    const response = { ...pageResponse(landing.id, landing.url, landing.title), path: landing.path, slug: landing.slug };
    const html = { ...htmlResponse(landing.id, landing.title), path: landing.path, slug: landing.slug, url: landing.url };
    const { history, view } = renderAt(address, data, (qc) => {
      qc.setQueryData(pageByPathQuery(address.slice(1)).queryKey, response);
      qc.setQueryData(pageQuery(landing.id, "docs").queryKey, response);
      qc.setQueryData(pageHtmlQuery(landing.id, "docs").queryKey, html);
    });
    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain(landing.title));
    await waitFor(() => {
      expect(history.location.pathname).toBe(expected);
      expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain(landing.title);
    });
  });

  it("waits for the tree before sending a url-less landing alias anywhere but its folder URL", async () => {
    let releaseTree!: () => void;
    const treeReady = new Promise<void>((resolve) => { releaseTree = resolve; });
    const data = tree([]);
    const landing = pageNode(INDEX_ID, "café/index.md", "Café Home", null);
    data.roots[0].tree.children = [{ ...folderNode("café", CAFE_URL, [landing]), title: "café" }];
    const notFound = stubNotFound();
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      if (new URL(String(input), "http://x").pathname === "/api/v1/tree") {
        await treeReady;
        return Response.json(data);
      }
      return notFound(input);
    }));
    const response = { ...pageResponse(INDEX_ID, null, landing.title), path: landing.path, slug: landing.slug };
    const { history, view } = renderAt("/docs/old-cafe", null, (qc) => {
      qc.setQueryData(pageByPathQuery("docs/old-cafe").queryKey, response);
      qc.setQueryData(pageQuery(INDEX_ID, "docs").queryKey, response);
      qc.setQueryData(pageHtmlQuery(INDEX_ID, "docs").queryKey, { ...htmlResponse(INDEX_ID, landing.title), path: landing.path });
    });
    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain(landing.title));
    expect(history.location.pathname).toBe("/docs/old-cafe");
    releaseTree();
    await waitFor(() => expect(history.location.pathname).toBe(CAFE_URL));
  });

  it("counts only direct children in the header and preserves diagram navigation", async () => {
    stubNotFound();
    const data = tree([
      { type: "folder", name: "nested", title: "API", description: null, path: "guides/nested", url: null, page_count: 9, children: [] },
      pageNode(PAGE_ID, "guides/one.md", "One", "/docs/guides/one"),
      { type: "diagram", title: "Flow", path: "guides/flow.mmd", url: "/browse/docs/guides/flow.mmd", source_url: "/assets/docs/guides/flow.mmd" },
    ]);
    const { view } = renderAt("/docs/guides", data);
    await waitFor(() => expect(view.container.querySelector("[data-pb-folder-counts]")?.textContent).toBe("1 folder · 1 page · 1 diagram"));
    const listing = view.container.querySelector("[data-pb-folder]")!;
    expect(listing.querySelector('[data-pb-folder-child="folder"]')?.tagName).toBe("DIV");
    expect(listing.querySelector(".fn")?.textContent).toBe("API");
    const diagram = listing.querySelector('[data-pb-folder-child="diagram"]')!;
    expect(diagram.getAttribute("href")).toBe("/browse/docs/guides/flow.mmd");
    expect(diagram.querySelector(".pb-pdot")).toBeNull();
    expect(diagram.querySelector('[data-pb-row-chevron][aria-hidden="true"]')).not.toBeNull();
  });

  it.each([
    { root: "docs", folder: "guides", url: "/docs/guides" },
    { root: "extra", folder: "guides/Deep & Exact", url: "/extra/guides/deep-exact" },
    { root: "extra", folder: "", url: "/extra" },
  ])("starts creation in the exact $root folder '$folder'", async ({ root, folder, url }) => {
    stubNotFound();
    const data: TreeResponse = { roots: [{ root, primary: true, available: true, editable: true,
      tree: { type: "folder", name: "", title: null, description: null, path: "", url: `/${root}`, page_count: 0,
        children: folder ? [{ type: "folder", name: "exact", title: "Exact", description: null, path: folder, url, page_count: 0, children: [] }] : [] },
    }] };
    const { view, history } = renderAt(url, data);
    await waitFor(() => expect(view.container.querySelector("[data-pb-folder]")).not.toBeNull());
    const listing = within(view.container.querySelector("[data-pb-folder]") as HTMLElement);
    expect(listing.getByText("0 folders · 0 pages")).toBeTruthy();
    fireEvent.click(listing.getByRole("link", { name: "New page here" }));
    await waitFor(() => expect(view.getByRole("dialog", { name: "New page" })).toBeTruthy());
    expect(history.location.pathname).toBe(url);
    expect(history.location.state.pbNewPage?.root).toBe(root);
    expect(history.location.state.pbNewPage?.folder).toBe(folder);
    expect((view.getByLabelText("Folder") as HTMLSelectElement).value).toBe(JSON.stringify(["folder", folder]));
  });

  it("explains the disabled create action on a read-only root when another root is editable", async () => {
    stubNotFound();
    const data = tree([]);
    data.roots[0].editable = false;
    data.roots.push({
      root: "extra", primary: false, available: true, editable: true,
      tree: { ...data.roots[0].tree, url: "/extra", children: [] },
    });
    const { view } = renderAt("/docs/guides", data);
    await waitFor(() => expect(view.container.querySelector("[data-pb-folder]")).not.toBeNull());
    const listing = within(view.container.querySelector("[data-pb-folder]") as HTMLElement);
    expect(listing.queryByRole("link", { name: "New page here" })).toBeNull();
    const action = listing.getByRole("button", { name: "New page here" });
    expect((action as HTMLButtonElement).disabled).toBe(true);
    const description = document.getElementById(action.getAttribute("aria-describedby") ?? "");
    expect(description?.textContent).toBe("This space is read-only.");
  });

  it("hides the folder create action when every root is read-only", async () => {
    stubNotFound();
    const data = tree([]);
    data.roots[0].editable = false;
    const { view } = renderAt("/docs/guides", data);
    await waitFor(() => expect(view.container.querySelector("[data-pb-folder]")).not.toBeNull());
    const listing = within(view.container.querySelector("[data-pb-folder]") as HTMLElement);
    expect(listing.queryByText("New page here")).toBeNull();
  });

  it("renders a README child's content at the folder URL — address bar unchanged, fetched by id", async () => {
    stubNotFound();
    const readmeTree = tree([
      pageNode(README_ID, "guides/README.md", "Guides Overview", "/docs/guides/readme"),
      pageNode(PAGE_ID, "guides/deploy-guide.md", "Deploy Guide", "/docs/guides/deploy-guide"),
    ]);
    const { history, view } = renderAt("/docs/guides", readmeTree, (qc) => {
      qc.setQueryData(pageHtmlQuery(README_ID, "docs").queryKey, htmlResponse(README_ID, "Guides Overview"));
      qc.setQueryData(pageQuery(README_ID, "docs").queryKey, pageResponse(README_ID, null, "Guides Overview"));
    });

    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain("Guides Overview"));
    expect(history.location.pathname).toBe("/docs/guides"); // a real view, not a redirect
    expect(view.container.querySelector("[data-pb-folder]")).toBeNull();
  });

  it("renders a collision-LOSER README child (url null) at the folder URL — the by-id fetch never consults url", async () => {
    stubNotFound();
    const loserReadmeTree = tree([
      pageNode(README_ID, "guides/README.md", "Guides Overview", null),
      pageNode(PAGE_ID, "guides/deploy-guide.md", "Deploy Guide", "/docs/guides/deploy-guide"),
    ]);
    const { history, view } = renderAt("/docs/guides", loserReadmeTree, (qc) => {
      qc.setQueryData(pageHtmlQuery(README_ID, "docs").queryKey, htmlResponse(README_ID, "Guides Overview"));
      qc.setQueryData(pageQuery(README_ID, "docs").queryKey, pageResponse(README_ID, null, "Guides Overview"));
    });

    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain("Guides Overview"));
    expect(history.location.pathname).toBe("/docs/guides");
    expect(view.container.querySelector("[data-pb-folder]")).toBeNull(); // README content, not the listing
  });

  it("a landing child whose frontmatter fetch fails still renders — rail degrades, doc never blanks", async () => {
    // The landing child is the one path where PageContent fetches the page by id itself; a 404 on
    // that frontmatter fetch must degrade the rail (no chip), never error the whole document.
    stubNotFound(); // both the by-path probe AND the un-primed pageQuery(README_ID, "docs") 404
    const readmeTree = tree([
      pageNode(README_ID, "guides/README.md", "Guides Overview", "/docs/guides/readme"),
      pageNode(PAGE_ID, "guides/deploy-guide.md", "Deploy Guide", "/docs/guides/deploy-guide"),
    ]);
    // Prime ONLY html (gates the view); leave pageQuery(README_ID, "docs") un-primed so its fetch 404s.
    const { view } = renderAt("/docs/guides", readmeTree, (qc) => {
      qc.setQueryData(pageHtmlQuery(README_ID, "docs").queryKey, htmlResponse(README_ID, "Guides Overview"));
    });

    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain("Guides Overview"));
    expect(view.container.querySelector("[data-pb-rail]")).not.toBeNull(); // doc rendered, rail present
    expect(view.container.querySelector(".pb-chip")).toBeNull(); // …but no status: frontmatter never loaded
  });

  it("prefers index over readme when both exist — web-native beats repo-native", async () => {
    stubNotFound();
    const bothTree = tree([
      pageNode(README_ID, "guides/README.md", "Readme Title", "/docs/guides/readme"),
      pageNode(INDEX_ID, "guides/Index.md", "Index Title", "/docs/guides/index"),
    ]);
    const { view } = renderAt("/docs/guides", bothTree, (qc) => {
      qc.setQueryData(pageHtmlQuery(INDEX_ID, "docs").queryKey, htmlResponse(INDEX_ID, "Index Title"));
      qc.setQueryData(pageQuery(INDEX_ID, "docs").queryKey, pageResponse(INDEX_ID, null, "Index Title"));
    });

    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain("Index Title"));
  });

  it("a folder WITH an index renders ONLY the index prose, suppressing the generated listing", async () => {
    stubNotFound();
    const withIndex = tree([
      pageNode(INDEX_ID, "guides/index.md", "Guides Home", "/docs/guides/index"),
      pageNode(PAGE_ID, "guides/deploy-guide.md", "Deploy Guide", "/docs/guides/deploy-guide"),
      { type: "folder", name: "advanced", title: "Advanced", description: null, path: "guides/advanced", url: "/docs/guides/advanced", page_count: 0, children: [] },
    ]);
    const { view } = renderAt("/docs/guides", withIndex, (qc) => {
      qc.setQueryData(pageHtmlQuery(INDEX_ID, "docs").queryKey, htmlResponse(INDEX_ID, "Guides Home"));
      qc.setQueryData(pageQuery(INDEX_ID, "docs").queryKey, pageResponse(INDEX_ID, null, "Guides Home"));
    });

    // The authored index renders as prose…
    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain("Guides Home"));
    // …and REPLACES the generated child listing entirely — children stay reachable via the sidebar
    // tree (which the full router still renders), but the landing region carries no listing.
    expect(view.container.querySelector("[data-pb-folder-children]")).toBeNull();
  });

  it("redirects a landing page's own bare URL to its folder URL — one canonical path", async () => {
    stubNotFound();
    const withIndex = tree([
      pageNode(INDEX_ID, "guides/index.md", "Guides Home", "/docs/guides/index"),
      pageNode(PAGE_ID, "guides/deploy-guide.md", "Deploy Guide", "/docs/guides/deploy-guide"),
    ]);
    // Land directly on the index page's OWN url — the second path the design used to allow.
    const { history, view } = renderAt("/docs/guides/index", withIndex, (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/index").queryKey, pageResponse(INDEX_ID, "/docs/guides/index", "Guides Home"));
      qc.setQueryData(pageHtmlQuery(INDEX_ID, "docs").queryKey, htmlResponse(INDEX_ID, "Guides Home"));
      qc.setQueryData(pageQuery(INDEX_ID, "docs").queryKey, pageResponse(INDEX_ID, null, "Guides Home"));
    });

    // The address bar canonicalizes to the folder URL, and the folder landing renders the index
    // prose as the WHOLE landing (no generated listing) — not a bare page.
    await waitFor(() => {
      expect(history.location.pathname).toBe("/docs/guides");
      expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain("Guides Home");
      expect(view.container.querySelector("[data-pb-folder-children]")).toBeNull();
    });
  });

  it("canonicalizes a landing page's bare URL to ITS OWN root's folder, not whichever root lists first", async () => {
    // Both roots hold `permalink/index.md` under one id - the normal shape of a copied corpus, and the
    // likeliest duplicate of all, since every root has a top-level index. An unscoped id lookup answers
    // with whichever entry comes first in wire order, and the caller turns that answer into a
    // history.replace: the reader is silently moved into another root's document, rendering perfectly.
    //
    // stubNotFound() is a PRECONDITION of assertion 2, not hygiene: after the replace, DocsPage remounts
    // on pageByPathQuery("extra/permalink"), deliberately unprimed, and ONLY an ApiError 404 takes the
    // <FolderLanding /> leg. Anything else renders PageError and assertion 2 fails under correct code.
    stubNotFound();
    const landingEntry = (root: string, id: string): TreeResponse["roots"][number] => ({
      root,
      available: true,
      editable: true,
      primary: root === "docs",
      tree: {
        type: "folder",
        name: "",
        title: null,
        description: null,
        path: "",
        url: rootUrl(root),
        page_count: 1,
        children: [
          {
            type: "folder",
            name: "permalink",
            title: "Permalink",
            description: null,
            path: "permalink",
            url: rootUrl(root, "/permalink"),
            page_count: 1,
            // The landing child, at its OWN bare-page url - the second address DocsPage canonicalizes away.
            children: [pageNode(id, "permalink/index.md", "Permalink Hub", rootUrl(root, "/permalink/index"))],
          },
        ],
      },
    });
    // The primary root is FIRST, and that ordering is part of the INPUT: the unscoped lookup is not used,
    // so the row cannot turn green merely because it answers `extra` BY LUCK.
    const bothRoots: TreeResponse = { roots: [landingEntry("docs", DUP_ID), landingEntry("extra", DUP_ID)] };
    // The mounted path is the landing's OWN url (DocsPage's effect is guarded on pathname === resolvedFor),
    // and the by-path prime's `url` equals it so the ALIAS branch cannot fire instead of the landing one.
    const { history, view } = renderAt("/extra/permalink/index", bothRoots, (qc) => {
      qc.setQueryData(
        pageByPathQuery("extra/permalink/index").queryKey,
        pageResponse(DUP_ID, "/extra/permalink/index", "Permalink Hub", "extra"),
      );
      qc.setQueryData(pageHtmlQuery(DUP_ID, "extra").queryKey, htmlResponse(DUP_ID, "Permalink Hub", "extra"));
      qc.setQueryData(pageQuery(DUP_ID, "extra").queryKey, pageResponse(DUP_ID, null, "Permalink Hub", "extra"));
    });

    await waitFor(() => expect(history.location.pathname).toBe("/extra/permalink"));
    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain("Permalink Hub"));
  });

  it("renders the generated listing in TREE ORDER within groups when no README/index child exists", async () => {
    stubNotFound();
    // Deliberately not alphabetical: the listing must follow the tree response order WITHIN each
    // group. The card/list rebuild groups subfolders (cards) ahead of pages (rows); each group's
    // own sequence is the tree order — so 'advanced' (the lone folder) leads, then the two pages
    // in their tree order (Zeta before the shadowed loser).
    const listingTree = tree([
      pageNode(PAGE_ID, "guides/zeta.md", "Zeta Page", "/docs/guides/zeta"),
      { type: "folder", name: "advanced", title: null, description: null, path: "guides/advanced", url: "/docs/guides/advanced", page_count: 0, children: [] },
      pageNode(LOSER_ID, "guides/shadowed.md", "Shadowed Page", null),
    ]);
    const { view } = renderAt("/docs/guides", listingTree);

    await waitFor(() => expect(view.container.querySelector("[data-pb-folder]")).not.toBeNull());
    expect(view.container.querySelector("[data-pb-folder] h1")?.textContent).toBe("Guides"); // _folder.yaml title
    // Read each child's primary label (folder name `.fn`, page title `.pt`), not the full card text.
    const items = [...view.container.querySelectorAll("[data-pb-folder-child]")];
    expect(items.map((li) => li.querySelector(".fn, .pt")?.textContent?.trim())).toEqual(["Advanced", "Zeta Page", "Shadowed Page"]);
    expect(view.container.querySelector('a[href="/docs/guides/zeta"]')).not.toBeNull();
    expect(view.container.querySelector('a[href="/docs/guides/advanced"]')).not.toBeNull();
    expect(view.container.querySelector(`a[href="/p/docs/${LOSER_ID}"]`)).not.toBeNull(); // loser via its ROOTED permalink
    // The folder trail is "docs / Guides" — the root crumb links home, the current crumb stays inert.
    // SINGLE-root fixture, so the crumb stays the URL-truthful "docs" (multi-root C5 names the root only
    // when there IS more than one — the same rule the sidebar headers and search badges follow).
    expect(view.container.querySelector('.pb-breadcrumbs a[href="/docs"]')?.textContent).toBe("docs");
  });

  it("renders compact folder title, direct count and path with plain title and chevron page rows", async () => {
    stubNotFound();
    const richTree = tree([
      { type: "folder", name: "advanced", title: "Advanced", description: "Deep operational topics.", path: "guides/advanced", url: "/docs/guides/advanced", page_count: 3, children: [] },
      pageNode(PAGE_ID, "guides/dated.md", "Dated Page", "/docs/guides/dated", "2026-05-30"),
      pageNode(LOSER_ID, "guides/undated.md", "Undated Page", "/docs/guides/undated"),
    ]);
    const { view } = renderAt("/docs/guides", richTree);

    await waitFor(() => expect(view.container.querySelector("[data-pb-folder]")).not.toBeNull());
    // Scope to the listing — the sidebar nav renders the same page links without listing markup.
    const listing = view.container.querySelector("[data-pb-folder]")!;
    const card = listing.querySelector('[data-pb-folder-child="folder"]')!;
    expect(card.querySelector(".fn")?.textContent).toBe("Advanced");
    expect(card.querySelector(".fm")).toBeNull();
    expect(card.querySelector(".fp")?.textContent).toBe("guides/advanced/");
    expect(card.querySelector(".fp")?.getAttribute("title")).toBe("guides/advanced/");
    expect(card.querySelector(".fc")?.textContent).toBe("3 pages");
    const dated = listing.querySelector(`a[href="/docs/guides/dated"]`)!;
    expect(dated.querySelector(".pdate, .pb-pdot")).toBeNull();
    expect(dated.getAttribute("data-pb-status")).toBe("active");
    expect(dated.querySelector('[data-pb-row-chevron][aria-hidden="true"]')).not.toBeNull();
    const undated = listing.querySelector(`a[href="/docs/guides/undated"]`)!;
    expect(undated.querySelector(".pdate")).toBeNull();
  });

  it("counts nested diagrams alongside direct Markdown pages in folder cards", async () => {
    stubNotFound();
    const diagram = {
      type: "diagram" as const,
      title: "flow.mmd",
      path: "guides/advanced/flow.mmd",
      url: "/browse/docs/guides/advanced/flow.mmd",
      source_url: "/assets/docs/guides/advanced/flow.mmd",
    };
    const nestedDiagram = {
      type: "diagram" as const,
      title: "nested.mmd",
      path: "guides/advanced/nested/nested.mmd",
      url: "/browse/docs/guides/advanced/nested/nested.mmd",
      source_url: "/assets/docs/guides/advanced/nested/nested.mmd",
    };
    const listingTree = tree([
      {
        type: "folder",
        name: "advanced",
        title: "Advanced",
        description: null,
        path: "guides/advanced",
        url: "/docs/guides/advanced",
        page_count: 1,
        children: [
          pageNode(PAGE_ID, "guides/advanced/notes.md", "Notes", "/docs/guides/advanced/notes"),
          diagram,
          {
            type: "folder",
            name: "nested",
            title: null,
            description: null,
            path: "guides/advanced/nested",
            url: "/docs/guides/advanced/nested",
            page_count: 0,
            children: [nestedDiagram],
          },
        ],
      },
    ]);
    const { view } = renderAt("/docs/guides", listingTree);

    await waitFor(() => expect(view.container.querySelector("[data-pb-folder]")).not.toBeNull());
    const card = view.container.querySelector('[data-pb-folder-child="folder"]')!;
    expect(card.querySelector(".fc")?.textContent).toContain("1 page · 2 diagrams");
  });

  it("keeps a nested-folder page out of the parent folder's direct page count", async () => {
    stubNotFound();
    const listingTree = tree([
      {
        type: "folder",
        name: "advanced",
        title: "Advanced",
        description: null,
        path: "guides/advanced",
        url: "/docs/guides/advanced",
        page_count: 0,
        children: [
          {
            type: "folder",
            name: "nested",
            title: null,
            description: null,
            path: "guides/advanced/nested",
            url: "/docs/guides/advanced/nested",
            page_count: 1,
            children: [pageNode(PAGE_ID, "guides/advanced/nested/notes.md", "Notes", "/docs/guides/advanced/nested/notes")],
          },
        ],
      },
    ]);
    const { view } = renderAt("/docs/guides", listingTree);

    await waitFor(() => expect(view.container.querySelector("[data-pb-folder]")).not.toBeNull());
    const card = view.container.querySelector('[data-pb-folder-child="folder"]')!;
    expect(card.querySelector(".fc")?.textContent).toBe("0 pages");
    expect(card.querySelector(".fp")?.textContent).toBe("guides/advanced/");
  });

  it("an UNAVAILABLE root's folder URL renders the outage state, never an empty listing (D5)", async () => {
    stubNotFound();
    // What the server actually sends for a root that is not serving: `available: false` and an EMPTY subtree (it
    // must never ship the stale carried listing). A client that reads only the tree sees a folder with no children
    // and draws "this directory is empty", telling an operator their docs are GONE when a disk is merely unmounted.
    // The pages under it 503 through their own requests; this view has no request to 503, so the flag is the only
    // thing that can tell the two apart.
    const downRoot: TreeResponse = {
      roots: [
        ...tree([]).roots,
        {
          root: "handbook",
          available: false,
          editable: true,
          primary: false,
          tree: { type: "folder", name: "", title: null, description: null, path: "", url: "/handbook", page_count: 0, children: [] },
        },
      ],
    };
    const { view } = renderAt("/handbook", downRoot);

    await waitFor(() => expect(view.container.querySelector("[data-pb-root-unavailable]")).not.toBeNull());
    expect(view.container.querySelector("[data-pb-root-unavailable]")?.textContent).toContain("handbook");
    expect(view.container.querySelector("[data-pb-folder]")).toBeNull(); // never the empty-directory lie
    expect(view.container.querySelector("[data-pb-folder-children]")).toBeNull();
  });

  it("a folder with a single direct page renders `· 1 page` (singular)", async () => {
    stubNotFound();
    const singularTree = tree([
      { type: "folder", name: "solo", title: null, description: null, path: "guides/solo", url: "/docs/guides/solo", page_count: 1, children: [] },
    ]);
    const { view } = renderAt("/docs/guides", singularTree);
    await waitFor(() => expect(view.container.querySelector("[data-pb-folder]")).not.toBeNull());
    const listing = view.container.querySelector("[data-pb-folder]")!;
    expect(listing.querySelector('[data-pb-folder-child="folder"] .fc')?.textContent).toContain("1 page");
  });

  it("renders the ROOT listing at bare /docs — 'docs' fallback heading, grouped tree order, non-link root crumb", async () => {
    const rootTree: TreeResponse = {
      roots: [
        {
          root: "docs",
          available: true,
          editable: true,
          primary: true,
          tree: {
            type: "folder",
            name: "",
            title: null,
            description: null,
            path: "",
            url: "/docs",
            page_count: 1,
            children: [
              pageNode(PAGE_ID, "welcome.md", "Welcome", "/docs/welcome"),
              { type: "folder", name: "guides", title: "Guides", description: null, path: "guides", url: "/docs/guides", page_count: 0, children: [] },
            ],
          },
        },
      ],
    };
    const { view } = renderAt("/docs", rootTree);

    await waitFor(() => expect(view.container.querySelector("[data-pb-folder]")).not.toBeNull());
    expect(view.container.querySelector("[data-pb-folder] h1")?.textContent).toBe("docs");
    // Folders (cards) group ahead of pages (rows): 'Guides' card then 'Welcome' row.
    const items = [...view.container.querySelectorAll("[data-pb-folder-child]")];
    expect(items.map((li) => li.querySelector(".fn, .pt")?.textContent?.trim())).toEqual(["Guides", "Welcome"]);
    expect(view.container.querySelector('a[href="/docs/welcome"]')).not.toBeNull();
    expect(view.container.querySelector('a[href="/docs/guides"]')).not.toBeNull();
    // On the root landing the trail is JUST the non-link "docs" crumb.
    const breadcrumbs = view.container.querySelector(".pb-breadcrumbs")!;
    expect(breadcrumbs.textContent?.trim()).toBe("docs");
    expect(breadcrumbs.querySelector("a")).toBeNull();
  });

  it("page shadows folder: by-path resolves FIRST and the folder view is never consulted", async () => {
    const fetchSpy = vi.fn(async () => new Response("{}", { status: 500 }));
    vi.stubGlobal("fetch", fetchSpy);
    // The tree carries a folder at /docs/guides WITH a README child — but a page owns the URL.
    const shadowedTree = tree([pageNode(README_ID, "guides/README.md", "Guides Overview", "/docs/guides/readme")]);
    const { view } = renderAt("/docs/guides", shadowedTree, (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides").queryKey, pageResponse(PAGE_ID, "/docs/guides", "Guides The Page"));
      qc.setQueryData(pageHtmlQuery(PAGE_ID, "docs").queryKey, htmlResponse(PAGE_ID, "Guides The Page"));
      qc.setQueryData(pageQuery(PAGE_ID, "docs").queryKey, pageResponse(PAGE_ID, "/docs/guides", "Guides The Page"));
    });

    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain("Guides The Page"));
    expect(view.container.querySelector("[data-pb-folder]")).toBeNull();
    expect(fetchSpy).not.toHaveBeenCalled(); // the README's html was never fetched
  });

  it("a _folder.yaml-less ancestor crumb shows its index child's frontmatter title", async () => {
    stubNotFound();
    // The `runbooks` folder has no _folder.yaml (title null) but carries an index titled "Runbooks";
    // its breadcrumb ancestor crumb derives that title via folderTitle, not the raw "runbooks" name.
    const crumbTree: TreeResponse = {
      roots: [
        {
          root: "docs",
          available: true,
          editable: true,
          primary: true,
          tree: {
            type: "folder",
            name: "",
            title: null,
            description: null,
            path: "",
            url: "/docs",
            page_count: 0,
            children: [
              {
                type: "folder",
                name: "runbooks",
                title: null,
                description: null,
                path: "runbooks",
                url: "/docs/runbooks",
                page_count: 2,
                children: [
                  pageNode(INDEX_ID, "runbooks/index.md", "Runbooks", "/docs/runbooks/index"),
                  pageNode(PAGE_ID, "runbooks/deploy.md", "Deploy", "/docs/runbooks/deploy"),
                ],
              },
            ],
          },
        },
      ],
    };
    const { view } = renderAt("/docs/runbooks/deploy", crumbTree, (qc) => {
      qc.setQueryData(pageByPathQuery("docs/runbooks/deploy").queryKey, { ...pageResponse(PAGE_ID, "/docs/runbooks/deploy", "Deploy"), path: "runbooks/deploy.md" });
      qc.setQueryData(pageHtmlQuery(PAGE_ID, "docs").queryKey, { ...htmlResponse(PAGE_ID, "Deploy"), path: "runbooks/deploy.md" });
      qc.setQueryData(pageQuery(PAGE_ID, "docs").queryKey, { ...pageResponse(PAGE_ID, "/docs/runbooks/deploy", "Deploy"), path: "runbooks/deploy.md" });
    });

    await waitFor(() => expect(view.container.querySelector(".pb-breadcrumbs")).not.toBeNull());
    const crumb = view.container.querySelector('.pb-breadcrumbs a[href="/docs/runbooks"]');
    expect(crumb).not.toBeNull();
    expect(crumb!.textContent).toBe("Runbooks"); // index title, not the raw "runbooks" dir name
  });

  it("still 404s when the location matches no folder url in the tree", async () => {
    stubNotFound();
    const { view } = renderAt("/docs/nope/never-existed", tree([]));
    await waitFor(() => expect(view.container.querySelector("[data-pb-not-found]")).not.toBeNull());
    expect(view.container.querySelector("[data-pb-folder]")).toBeNull();
  });

  it("renders the primary guides folder at its root-qualified URL", async () => {
    // After the URL flip, the primary root owns `/docs/guides`, so the server-issued folder URL is a valid landing.
    stubNotFound();
    const shadowingTree = tree([pageNode(PAGE_ID, "guides/deploy-guide.md", "Deploy Guide", "/docs/guides/deploy-guide")]);
    const { history, view } = renderAt("/docs/guides", shadowingTree);

    await waitFor(() => expect(view.container.querySelector("[data-pb-folder]")).not.toBeNull());
    expect(view.container.querySelector("[data-pb-folder] h1")?.textContent).toBe("Guides");
    expect(view.container.querySelector("[data-pb-folder-children]")?.textContent).toContain("Deploy Guide");
    expect(history.location.pathname).toBe("/docs/guides"); // no rewrite: the address stays what was asked for
  });

  it("an unknown primary-root page path stays NotFound - /docs/nope", async () => {
    stubNotFound();
    const { view } = renderAt("/docs/nope", tree([]));
    await waitFor(() => expect(view.container.querySelector("[data-pb-not-found]")).not.toBeNull());
    expect(view.container.querySelector("[data-pb-folder]")).toBeNull();
  });

  it("hides the discussions link on an unknown root when all discussions are disabled", async () => {
    stubNotFound();
    const data = tree([]);
    data.roots[0].discussionsEnabled = false;
    const { view } = renderAt("/nope/x", data);
    await waitFor(() => expect(view.container.querySelector("[data-pb-not-found]")).not.toBeNull());
    expect(view.queryByRole("link", { name: "Browse discussions" })).toBeNull();
  });

  it("cross-root SAME relative folder path: the entry-returning lookup picks the right root's folder", async () => {
    // Two entries both hold `guides/`; the /extra/guides landing must render the EXTRA
    // entry's listing (its title, its child urls), never the primary root's - the entry carries the root.
    stubNotFound();
    const entry = (root: string, title: string): TreeResponse["roots"][number] => ({
      root,
      available: true,
      editable: true,
      primary: root === "docs",
      tree: {
        type: "folder",
        name: "",
        title: null,
        description: null,
        path: "",
        url: rootUrl(root),
        page_count: 0,
        children: [
          {
            type: "folder",
            name: "guides",
            title,
            description: null,
            path: "guides",
            url: rootUrl(root, "/guides"),
            page_count: 1,
            children: [pageNode(`${root}-page`, "guides/setup.md", `${title} Setup`, rootUrl(root, "/guides/setup"))],
          },
        ],
      },
    });
    const twoRoots: TreeResponse = { roots: [entry("docs", "Main Guides"), entry("extra", "Extra Guides")] };
    const { view } = renderAt("/extra/guides", twoRoots);

    await waitFor(() => expect(view.container.querySelector("[data-pb-folder] h1")?.textContent).toBe("Extra Guides"));
    // Scoped to the LISTING: the sidebar legitimately links both roots' pages.
    const listing = view.container.querySelector("[data-pb-folder]")!;
    expect(listing.querySelector('a[href="/extra/guides/setup"]')).not.toBeNull();
    expect(listing.querySelector('a[href="/docs/guides/setup"]')).toBeNull();
  });

  it("a folder LANDING reads BOTH of its id-addressed queries by root (the one path where the by-id leg is live)", async () => {
    // FolderLanding passes no `page` prop, so PageContent's `pageQuery` leg is ENABLED here and
    // nowhere else - every other route seeds it. Both legs are therefore watchable, one assertion
    // each: the prose comes from the html read, the rail's Owner row from the metadata read.
    stubNotFound();
    const landingEntry = (root: string, id: string): TreeResponse["roots"][number] => ({
      root,
      available: true,
      editable: true,
      primary: root === "docs",
      tree: {
        type: "folder",
        name: "",
        title: null,
        description: null,
        path: "",
        url: rootUrl(root),
        page_count: 1,
        children: [
          {
            type: "folder",
            name: "permalink",
            title: "Permalink",
            description: null,
            path: "permalink",
            url: rootUrl(root, "/permalink"),
            page_count: 1,
            // The folder's SOLE child is the landing (`index` stem), so landingPage picks it and
            // FolderLanding renders <PageContent> rather than a generated listing.
            children: [pageNode(id, "permalink/index.md", "Permalink Hub", rootUrl(root, "/permalink"))],
          },
        ],
      },
    });
    // The SAME id in both roots - the whole point of the row.
    const bothRoots: TreeResponse = { roots: [landingEntry("docs", DUP_ID), landingEntry("extra", DUP_ID)] };
    // extra FIRST, the primary root LAST: a key-SHAPE regression makes the two primes COLLIDE rather than miss,
    // and the last write wins, so the primary root's values are what a collision renders. That is what the
    // "and NOT primary-root-..." clauses below observe, on top of the plain miss.
    const { view } = renderAt("/extra/permalink", bothRoots, (qc) => {
      qc.setQueryData(pageHtmlQuery(DUP_ID, "extra").queryKey, htmlResponse(DUP_ID, "Permalink Hub", "extra"));
      qc.setQueryData(pageQuery(DUP_ID, "extra").queryKey, {
        ...pageResponse(DUP_ID, "/extra/permalink", "Permalink Hub", "extra"),
        frontmatter: { owner: "extra-owner" },
      });
      qc.setQueryData(pageHtmlQuery(DUP_ID, "docs").queryKey, htmlResponse(DUP_ID, "Main Hub"));
      qc.setQueryData(pageQuery(DUP_ID, "docs").queryKey, {
        ...pageResponse(DUP_ID, "/docs/permalink", "Main Hub"),
        frontmatter: { owner: "main-owner" },
      });
    });

    // (1) the html leg
    await waitFor(() => expect(view.container.querySelector(".pb-prose h1")?.textContent).toContain("Permalink Hub"));
    expect(view.container.querySelector(".pb-prose h1")?.textContent).not.toContain("Main Hub");
    // (2) the metadata leg. The rail CARD renders unconditionally and only its Owner ROW is
    // frontmatter-gated, so this reads the card's TEXT - a `not.toBeNull()` on the card would be green
    // under every back-out in this row.
    const rail = view.container.querySelector("[data-pb-rail-meta]");
    expect(rail).not.toBeNull();
    expect(rail!.textContent).toContain("extra-owner");
    expect(rail!.textContent).not.toContain("main-owner");
  });

  it("breadcrumb ancestor crumbs link to their folder landing urls", async () => {
    stubNotFound();
    const crumbTree = tree([pageNode(PAGE_ID, "guides/deploy-guide.md", "Deploy Guide", "/docs/guides/deploy-guide")]);
    const { view } = renderAt("/docs/guides/deploy-guide", crumbTree, (qc) => {
      qc.setQueryData(pageByPathQuery("docs/guides/deploy-guide").queryKey, {
        ...pageResponse(PAGE_ID, "/docs/guides/deploy-guide", "Deploy Guide"),
        path: "guides/deploy-guide.md",
      });
      qc.setQueryData(pageHtmlQuery(PAGE_ID, "docs").queryKey, { ...htmlResponse(PAGE_ID, "Deploy Guide"), path: "guides/deploy-guide.md" });
      qc.setQueryData(pageQuery(PAGE_ID, "docs").queryKey, { ...pageResponse(PAGE_ID, "/docs/guides/deploy-guide", "Deploy Guide"), path: "guides/deploy-guide.md" });
    });

    await waitFor(() => expect(view.container.querySelector(".pb-breadcrumbs")).not.toBeNull());
    const crumb = view.container.querySelector('.pb-breadcrumbs a[href="/docs/guides"]');
    expect(crumb).not.toBeNull();
    expect(crumb!.textContent).toBe("Guides");
    // The trail opens with the root crumb — "docs / Guides / Deploy Guide", both ancestors clickable.
    // SINGLE-root fixture, so the crumb keeps its URL-truthful "docs" (see the note above).
    const rootCrumb = view.container.querySelector('.pb-breadcrumbs a[href="/docs"]');
    expect(rootCrumb).not.toBeNull();
    expect(rootCrumb!.textContent).toBe("docs");
  });
});
