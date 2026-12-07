import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { pageByPathQuery, pageQuery, sessionQuery, treeQuery } from "../api/queries";
import type { TreeResponse } from "../api/types";
import { ROOT_UNAVAILABLE } from "../components/ErrorView";
import { createAppRouter } from "../router";

/**
 * C4: the chrome "New" action decides WHICH ROOT a create writes into, by carrying `?root=` from the
 * root URL space the reader is standing in. That answer comes from the tree, so until the tree
 * resolves there is no answer. A `/new` link without `?root=` carries no root in the address; the
 * create form derives its destination from the primary wire entry.
 * On an extra-root page that is a SILENT write into the wrong repository, which is why the pending
 * window disables the action instead of guessing.
 */

const HANDBOOK_PAGE = "/handbook/guides/onboarding";
const PAGE_ID = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
/** The ROOTED permalink of a handbook page - a collision loser's ONLY address (it has no `/docs` one). */
const HANDBOOK_PERMALINK = `/p/handbook/${PAGE_ID}`;

const tree: TreeResponse = {
  roots: [
    { root: "docs", available: true, editable: true, primary: true, tree: { type: "folder", name: "", title: null, description: null, path: "", url: "/docs", page_count: 0, children: [] } },
    { root: "handbook", available: true, editable: true, primary: false, tree: { type: "folder", name: "", title: null, description: null, path: "", url: "/handbook", page_count: 0, children: [] } },
  ],
};
const AUTHED = { authenticated: true, username: "admin", csrf_token: "c", auth_mode: "builtin" };

/** The same topology with `handbook` READ-ONLY — the default `plainbase root add` produces. */
const readOnlyHandbook: TreeResponse = {
  roots: [tree.roots[0], { ...tree.roots[1], editable: false }],
};

/** `handbook` EDITABLE but not serving (an unmounted disk). The tree still LISTS it (that is how the client
 *  tells "down" from "gone"), so `editable` alone still said yes and offered a create that can only 503. */
const unavailableHandbook: TreeResponse = {
  roots: [tree.roots[0], { ...tree.roots[1], available: false }],
};

/** [primeTree] false leaves the tree query in flight forever — the window under test. */
function renderShell(primeTree: boolean, seeded: TreeResponse = tree, at: string = HANDBOOK_PAGE) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  queryClient.setQueryData(sessionQuery.queryKey, AUTHED);
  if (primeTree) queryClient.setQueryData(treeQuery.queryKey, seeded);
  if (primeTree && [HANDBOOK_PAGE, HANDBOOK_PERMALINK, `/p/${PAGE_ID}`].includes(at)) {
    const resolved = { id: PAGE_ID, root: "handbook", path: "guides/onboarding.md", title: "Onboarding", slug: "onboarding",
      url: at.startsWith("/p/") ? null : HANDBOOK_PAGE, markdown: "# Onboarding", frontmatter: {}, content_hash: "hash", commit: null,
      id_materialized: true, citation: { page_id: PAGE_ID, heading_id: null, path: "guides/onboarding.md", content_hash: "hash", commit: null, uri: "plainbase://onboarding" } };
    queryClient.setQueryData(pageByPathQuery("handbook/guides/onboarding").queryKey, resolved);
    queryClient.setQueryData(pageQuery(PAGE_ID, "handbook").queryKey, resolved);
    queryClient.setQueryData(pageQuery(PAGE_ID, null).queryKey, resolved);
  }
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "/api/v1/tree") return new Promise<Response>(() => {}); // never settles
      return new Response(JSON.stringify({ error: { code: "not_found", message: "no" } }), { status: 404 });
    }),
  );
  const history = createMemoryHistory({ initialEntries: [at] });
  const router = createAppRouter(queryClient, history);
  return render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
}

afterEach(() => vi.unstubAllGlobals());

describe("the chrome New action", () => {
  it("keeps the authenticated Review queue reachable in the sidebar", async () => {
    const view = renderShell(true);
    const review = await waitFor(() => {
      const link = view.container.querySelector('[data-pb-sidebar] [data-pb-review-nav]');
      expect(link).not.toBeNull();
      return link!;
    });
    expect(review.getAttribute("href")).toBe("/review");
    expect(review.getAttribute("aria-label")).toBe("Review queue");
  });

  it("keeps the discussion chooser rootless", async () => {
    const view = renderShell(true, tree, "/discussions");
    const action = await waitFor(() => {
      const el = view.container.querySelector("[data-pb-new-page]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(action.getAttribute("href")).toBe("/new?root=docs");
    expect(view.container.querySelector("[data-pb-discussions-nav]")).toBeNull();
  });

  it("pins New to an extra-root discussion and disables it for an unknown named root", async () => {
    const view = renderShell(true, tree, "/discussions/handbook/thread");
    const action = await waitFor(() => {
      const el = view.container.querySelector("[data-pb-new-page]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(action.getAttribute("href")).toBe("/new?root=handbook");
    view.unmount();
    const unknown = renderShell(true, tree, "/discussions/nosuchroot/thread");
    const disabled = await waitFor(() => {
      const el = unknown.container.querySelector("[data-pb-new-page]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(disabled.hasAttribute("disabled")).toBe(true);
  });
  it.each(["/discussions/handbook/", "/discussions/handbook/thread/", "/discussions/handbook/thread/deeper"])(
    "keeps the named root on a rejected discussion address at %s",
    async (address) => {
      const view = renderShell(true, tree, address);
      const action = await waitFor(() => {
        const el = view.container.querySelector("[data-pb-new-page]");
        expect(el).not.toBeNull();
        return el!;
      });
      expect(action.getAttribute("href")).toBe("/new?root=handbook");
      await waitFor(() => expect(view.container.querySelector("[data-pb-not-found]")).not.toBeNull());
      expect(vi.mocked(fetch)).not.toHaveBeenCalled();
    },
  );
  it("does not fall back to primary on a rejected unknown discussion root", async () => {
    const view = renderShell(true, tree, "/discussions/nosuchroot/thread/deeper");
    const action = await waitFor(() => {
      const el = view.container.querySelector("[data-pb-new-page]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(action.tagName).toBe("BUTTON");
    expect(action.hasAttribute("disabled")).toBe(true);
    await waitFor(() => expect(view.container.querySelector("[data-pb-not-found]")).not.toBeNull());
    expect(vi.mocked(fetch)).not.toHaveBeenCalled();
  });
  it.each(["/discussions/handbook%2Fdocs/thread", "/discussions/handbook%ZZ/thread"])(
    "keeps New disabled for an invalid named discussion root at %s",
    async (address) => {
      const view = renderShell(true, tree, address);
      const action = await waitFor(() => {
        const el = view.container.querySelector("[data-pb-new-page]");
        expect(el).not.toBeNull();
        return el!;
      });
      expect(action.tagName).toBe("BUTTON");
      expect(action.hasAttribute("disabled")).toBe(true);
      expect(view.container.querySelector("[data-pb-not-found]")).not.toBeNull();
    },
  );
  it("carries the current root once the tree has resolved", async () => {
    const view = renderShell(true);
    const action = await waitFor(() => {
      const el = view.container.querySelector("[data-pb-new-page]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(action.getAttribute("href")).toBe("/new?root=handbook&folder=guides");
  });

  it("is DISABLED while the tree is still in flight, never a link that would create in the primary root", async () => {
    const view = renderShell(false);
    const action = await waitFor(() => {
      const el = view.container.querySelector("[data-pb-new-page]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(action.tagName).toBe("BUTTON");
    expect(action.hasAttribute("disabled")).toBe(true);
    // The failure this guards: an anchor to a rootless /new, from a page that lives in `handbook`.
    expect(action.getAttribute("href")).toBeNull();
  });

  it("is DISABLED on a READ-ONLY root — the create could only ever answer 403 root_not_editable", async () => {
    // `plainbase root add` defaults an extra root to `editable = false`, so this is the DEFAULT state of a
    // CLI-added root, not an exotic one. An enabled action here walks the reader into the editor, takes the
    // title they type, and fails at save. Same call as the pending window: disabled beats wrong.
    const view = renderShell(true, readOnlyHandbook);
    const action = await waitFor(() => {
      const el = view.container.querySelector("[data-pb-new-page]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(action.tagName).toBe("BUTTON");
    expect(action.hasAttribute("disabled")).toBe(true);
    expect(action.getAttribute("title")).toBe("This root is read-only");
  });

  it("hides New when every root is read-only", async () => {
    const view = renderShell(true, {
      roots: tree.roots.map((root) => ({ ...root, editable: false })),
    });
    await waitFor(() => expect(view.container.querySelector("[data-pb-header]")).not.toBeNull());
    expect(view.container.querySelector("[data-pb-new-page]")).toBeNull();
  });

  it("carries the root of a ROOTED PERMALINK too - a collision loser has no /docs address to read it from", async () => {
    // Root URL ownership is not the only way a reader stands in a root: a path-space collision
    // loser is reachable ONLY at `/p/{root}/{id}`, so reading the location as "no root" sends that reader's
    // new page into the primary root - the same silent write into the wrong repository the pending window exists to stop.
    const view = renderShell(true, tree, HANDBOOK_PERMALINK);
    const action = await waitFor(() => {
      const el = view.container.querySelector("[data-pb-new-page]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(action.getAttribute("href")).toBe("/new?root=handbook&folder=guides");
  });

  it("uses a resolved bare permalink's own root and folder", async () => {
    // A resolved bare permalink supplies its own root and raw path; creation must not fall back to primary.
    const view = renderShell(true, tree, `/p/${PAGE_ID}`);
    const action = await waitFor(() => {
      const el = view.container.querySelector("[data-pb-new-page]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(action.getAttribute("href")).toBe("/new?root=handbook&folder=guides");
  });

  it("is DISABLED on a permalink naming a root the tree does not carry - unknown is not writable", async () => {
    // The permalink root is NOT validated against the registry before it is answered: an unknown name flows
    // into the same `entryFor` miss every other unknown root hits, and unknown roots do not take writes.
    const view = renderShell(true, tree, `/p/nosuchroot/${PAGE_ID}`);
    const action = await waitFor(() => {
      const el = view.container.querySelector("[data-pb-new-page]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(action.tagName).toBe("BUTTON");
    expect(action.hasAttribute("disabled")).toBe(true);
  });

  it("is DISABLED on an UNAVAILABLE root - an editable root whose disk is not mounted can only answer 503", async () => {
    // `editable` and `available` are two bits and the gate needs BOTH: an unmounted-but-editable root passed the
    // editable check, so "New" stayed live on a root where the create could only ever 503 `root_unavailable`.
    const view = renderShell(true, unavailableHandbook);
    const action = await waitFor(() => {
      const el = view.container.querySelector("[data-pb-new-page]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(action.tagName).toBe("BUTTON");
    expect(action.hasAttribute("disabled")).toBe(true);
    // And it must not call an OUTAGE "read-only": the reader would go looking for a permission they do have.
    expect(action.getAttribute("title")).toBe(ROOT_UNAVAILABLE.headline("handbook"));
  });
});
