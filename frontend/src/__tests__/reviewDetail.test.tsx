import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { act, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { clearCsrfToken } from "../api/csrf";
import { changeQuery, sessionQuery, treeQuery } from "../api/queries";
import type { ChangeDetail, TreeResponse } from "../api/types";
import { createAppRouter } from "../router";

/**
 * P4 review detail (WI-5). Mocked fetch drives the GET detail + the approve/reject/rebase POSTs. Pins the F3
 * drift rules (banner = base_drifted || CONFLICTED; approve enabled only on a clean PENDING; rebase only on
 * CONFLICTED) and the F4 wire (approve no body, reject `{comment}`), plus the SERVER diff rendered verbatim.
 */

const ID = "rev-1";
const emptyTree: TreeResponse = { roots: [{ root: "docs", displayName: "Documentation", available: true, editable: true, primary: true, tree: { type: "folder", name: "", title: null, description: null, path: "", url: "/docs", page_count: 0, children: [] } }] };
const AUTHED = { authenticated: true, username: "admin", csrf_token: "csrf-xyz", auth_mode: "builtin" };

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
}

function detail(over: Partial<ChangeDetail>): ChangeDetail {
  return {
    id: ID,
    operation: "edit",
    status: "PENDING",
    root: "docs",
    target_path: "guides/deploy-guide.md",
    page_id: "page-1",
    base_hash: "sha256:base",
    base_drifted: false,
    author_label: "agent: ci",
    author_issuer: "agent",
    author_external_id: "tok-1",
    created_at: "2026-06-26T10:00:00Z",
    rationale: "tighten the rollback steps",
    unified_diff: ["@@ -1 +1 @@", " context", "-removed", "+added"].join("\n"),
    approver_issuer: null,
    approver_external_id: null,
    decision_comment: null,
    decided_at: null,
    applied_commit: null,
    status_reason: null,
    ...over,
  };
}

interface Call {
  url: string;
  init: RequestInit;
}

/** Mounts ReviewDetail via the full router; GET serves the (mutable) detail, POSTs are recorded + answered. */
function renderDetail(initial: ChangeDetail, opts: { onPost?: (url: string) => Response | Promise<Response>; onSession?: () => Response; onDetail?: (id: string) => Response | Promise<Response>; nextDetail?: ChangeDetail } = {}) {
  let current = initial;
  let detailReads = 0;
  const posts: Call[] = [];
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  queryClient.setQueryData(treeQuery.queryKey, emptyTree);
  queryClient.setQueryData(sessionQuery.queryKey, AUTHED);

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input.toString();
      const method = init?.method ?? "GET";
      if (url === "/api/v1/session") return opts.onSession?.() ?? jsonResponse(AUTHED);
      if (url === "/api/v1/tree") return jsonResponse(emptyTree);
      if (method === "POST") {
        posts.push({ url, init: init ?? {} });
        const response = await (opts.onPost ? opts.onPost(url) : jsonResponse({ new_hash: "sha256:new", commit_sha: "c1", applied_at: "2026-06-26T11:00:00Z", warnings: null }));
        if (response.ok && opts.nextDetail) current = opts.nextDetail;
        return response;
      }
      if (url.startsWith("/api/v1/changes/")) {
        detailReads++;
        return opts.onDetail?.(decodeURIComponent(url.slice("/api/v1/changes/".length))) ?? jsonResponse(current);
      }
      return jsonResponse({});
    }),
  );

  const history = createMemoryHistory({ initialEntries: [`/review/${ID}`] });
  const router = createAppRouter(queryClient, history);
  const view = render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  return { view, posts, queryClient, router, get detailReads() { return detailReads; }, replaceDetail: (value: ChangeDetail) => { current = value; } };
}

function approveBtn(view: ReturnType<typeof render>) {
  return view.container.querySelector<HTMLButtonElement>("[data-pb-review-approve]");
}

beforeEach(() => clearCsrfToken());
afterEach(() => vi.unstubAllGlobals());

describe("review detail", () => {
  it.each(["approve", "reject", "rebase"])("clears the superseded permission banner only after an explicit successful %s", async (action) => {
    let sends = 0;
    const initial = detail({ status: action === "rebase" ? "CONFLICTED" : "PENDING" });
    const recovered = detail({ status: action === "approve" ? "APPLIED" : action === "reject" ? "REJECTED" : "PENDING" });
    const f = renderDetail(initial, {
      onPost: () => ++sends === 1 ? jsonResponse({ error: { code: "forbidden", message: "Denied" } }, 403) : jsonResponse(recovered),
      nextDetail: recovered,
    });
    const comment = await f.view.findByRole("textbox");
    fireEvent.change(comment, { target: { value: "Keep permission recovery draft" } });
    const button = () => f.view.container.querySelector<HTMLButtonElement>(`[data-pb-review-${action}]`)!;
    await waitFor(() => expect(button()?.disabled).toBe(false));
    fireEvent.click(button());
    await f.view.findByText("You don't have access to review changes.");
    expect(f.posts).toHaveLength(1); expect(f.view.getByRole("textbox")).toBe(comment);
    expect(comment).toHaveProperty("value", "Keep permission recovery draft");
    await act(async () => { await f.queryClient.refetchQueries({ queryKey: changeQuery(ID).queryKey, exact: true }); });
    expect(f.view.getByText("You don't have access to review changes.")).toBeTruthy();
    const reads = f.detailReads;
    await waitFor(() => expect(button()?.disabled).toBe(false));
    fireEvent.click(button());
    await waitFor(() => expect(f.queryClient.getQueryData(changeQuery(ID).queryKey)?.status).toBe(recovered.status));
    expect(f.detailReads).toBeGreaterThan(reads);
    expect(f.posts.map((post) => post.url)).toEqual([`/api/v1/changes/${ID}/${action}`, `/api/v1/changes/${ID}/${action}`]);
    expect(f.view.queryByText("You don't have access to review changes.")).toBeNull();
    expect(f.view.getByRole("textbox")).toBe(comment); expect(comment).toHaveProperty("value", "Keep permission recovery draft");
  });

  it("retains the original rejection draft after logout, a sent Reject 401 and its failed detail inspection", async () => {
    let signedOut = false;
    let retryResponse: Promise<Response> | undefined;
    const unauthorized = () => jsonResponse({ error: { code: "unauthorized", message: "Sign in required" } }, 401);
    const f = renderDetail(detail({}), {
      onSession: () => jsonResponse(signedOut ? { ...AUTHED, authenticated: false, username: null, csrf_token: null } : AUTHED),
      onPost: (url) => {
        if (url.endsWith("/logout")) { signedOut = true; return new Response(null, { status: 204 }); }
        return unauthorized();
      },
      onDetail: () => retryResponse ?? (signedOut ? unauthorized() : jsonResponse(detail({}))),
    });
    const comment = await f.view.findByRole("textbox");
    fireEvent.change(comment, { target: { value: "Keep this rejection draft after sign-out" } });
    fireEvent.click(f.view.getByRole("button", { name: "Sign out" }));
    await f.view.findByText(/Signed out\. Loaded content/);
    await waitFor(() => expect(f.view.getByRole("button", { name: "Sign in" })).toHaveProperty("disabled", false));
    const reads = f.detailReads;
    fireEvent.click(f.view.container.querySelector<HTMLButtonElement>("[data-pb-review-reject]")!);
    await waitFor(() => {
      const query = f.queryClient.getQueryState(changeQuery(ID).queryKey);
      expect(query?.status).toBe("error");
      expect(query?.fetchStatus).toBe("idle");
    });
    expect(f.detailReads).toBe(reads + 1);
    expect(f.posts.filter((call) => call.url.includes("/changes/"))).toHaveLength(1);
    expect(f.view.container.querySelector("[data-pb-review-comment]")).toBe(comment);
    expect(comment).toHaveProperty("value", "Keep this rejection draft after sign-out");
    expect(f.view.container.querySelector("[data-pb-cached-read]")?.textContent).toContain("Sign in to refresh this review.");
    expect(f.view.container.querySelector("[data-pb-cached-read]")?.textContent).toContain("Showing an earlier copy, which may be out of date.");
    expect(f.view.getByRole("button", { name: "Retry review" })).toHaveProperty("disabled", false);

    const failures = f.queryClient.getQueryState(changeQuery(ID).queryKey)!.errorUpdateCount;
    fireEvent.click(f.view.getByRole("button", { name: "Retry review" }));
    await waitFor(() => {
      const query = f.queryClient.getQueryState(changeQuery(ID).queryKey);
      expect(query?.errorUpdateCount).toBe(failures + 1);
      expect(query?.status).toBe("error");
      expect(query?.fetchStatus).toBe("idle");
    });
    expect(f.view.container.querySelector("[data-pb-review-comment]")).toBe(comment);
    expect(comment).toHaveProperty("value", "Keep this rejection draft after sign-out");
    expect(f.view.container.querySelector("[data-pb-cached-read]")).not.toBeNull();

    let release!: (response: Response) => void;
    retryResponse = new Promise<Response>((resolve) => { release = resolve; });
    fireEvent.click(f.view.getByRole("button", { name: "Retry review" }));
    try {
      await waitFor(() => expect(f.view.getByRole("button", { name: "Retry review" })).toHaveProperty("disabled", true));
      expect(f.view.container.querySelector("[data-pb-review-comment]")).toBe(comment);
    } finally {
      await act(async () => release(jsonResponse(detail({ rationale: "Current server review after explicit retry" }))));
      await waitFor(() => expect(f.queryClient.getQueryState(changeQuery(ID).queryKey)?.fetchStatus).toBe("idle"));
    }
    await f.view.findByText("Current server review after explicit retry");
    expect(f.queryClient.getQueryState(changeQuery(ID).queryKey)?.status).toBe("success");
    expect(f.view.container.querySelector("[data-pb-cached-read]")).toBeNull();
    expect(f.view.container.querySelector("[data-pb-review-comment]")).toBe(comment);
    expect(comment).toHaveProperty("value", "Keep this rejection draft after sign-out");
    expect(f.posts.filter((call) => call.url.includes("/changes/"))).toHaveLength(1);
    expect(f.detailReads).toBe(reads + 3);
  });

  it.each([
    [403, "Access to this review was denied."],
    [429, "The server is limiting requests."],
    [503, "Could not refresh this review."],
    ["network", "Could not refresh this review."],
  ] as const)("retains the same cached review draft on a settled %s GET failure", async (failure, reason) => {
    let fail = false;
    const f = renderDetail(detail({}), { onDetail: () => {
      if (!fail) return jsonResponse(detail({}));
      if (failure === "network") throw new TypeError("Network unavailable");
      return jsonResponse({ error: { code: "read_failed", message: "Review read failed" } }, failure);
    } });
    const comment = await f.view.findByRole("textbox");
    fireEvent.change(comment, { target: { value: "Keep cached review comment" } });
    fail = true;
    await act(async () => { await f.queryClient.invalidateQueries({ queryKey: changeQuery(ID).queryKey }); });
    await waitFor(() => {
      expect(f.queryClient.getQueryState(changeQuery(ID).queryKey)?.status).toBe("error");
      expect(f.queryClient.getQueryState(changeQuery(ID).queryKey)?.fetchStatus).toBe("idle");
      expect(f.view.container.querySelector("[data-pb-cached-read]")?.textContent).toContain(reason);
    });
    expect(f.view.container.querySelector("[data-pb-cached-read]")?.textContent).toContain("Showing an earlier copy, which may be out of date.");
    expect(f.view.getByRole("textbox")).toBe(comment);
    expect(comment).toHaveProperty("value", "Keep cached review comment");
    expect(f.posts).toHaveLength(0);
  });

  it.each([401, 503, "network"] as const)("shows the existing error without invented cached detail on initial %s", async (failure) => {
    const f = renderDetail(detail({}), { onDetail: () => {
      if (failure === "network") throw new TypeError("Network unavailable");
      return jsonResponse({ error: { code: "read_failed", message: "Initial review read failed" } }, failure);
    } });
    await f.view.findByRole("heading", { name: "Something went wrong" });
    expect(f.queryClient.getQueryState(changeQuery(ID).queryKey)?.status).toBe("error");
    expect(f.queryClient.getQueryState(changeQuery(ID).queryKey)?.fetchStatus).toBe("idle");
    expect(f.queryClient.getQueryData(changeQuery(ID).queryKey)).toBeUndefined();
    expect(f.view.container.querySelector("[data-pb-cached-read]")).toBeNull();
    expect(f.view.container.querySelector("[data-pb-review-detail]")).toBeNull();
    expect(f.view.queryByRole("button", { name: "Retry review" })).toBeNull();
    expect(f.posts).toHaveLength(0);
  });

  it("renders NotFound for a cached detail's 404 instead of retaining the stale review", async () => {
    let missing = false;
    const f = renderDetail(detail({}), { onDetail: () => missing ?
      jsonResponse({ error: { code: "not_found", message: "Review not found" } }, 404) : jsonResponse(detail({})) });
    const comment = await f.view.findByRole("textbox");
    fireEvent.change(comment, { target: { value: "No stale review on a terminal 404" } });
    missing = true;
    await act(async () => { await f.queryClient.invalidateQueries({ queryKey: changeQuery(ID).queryKey }); });
    await f.view.findByRole("heading", { name: "Page not found" });
    expect(f.queryClient.getQueryState(changeQuery(ID).queryKey)?.status).toBe("error");
    expect(f.queryClient.getQueryState(changeQuery(ID).queryKey)?.fetchStatus).toBe("idle");
    expect(f.view.container.querySelector("[data-pb-review-detail]")).toBeNull();
    expect(f.view.container.querySelector("[data-pb-cached-read]")).toBeNull();
    expect(f.posts).toHaveLength(0);
  });

  it("resets the comment for a different proposal through real router navigation", async () => {
    const f = renderDetail(detail({}), { onDetail: (id) => jsonResponse(detail({ id, rationale: `Review ${id}` })) });
    const comment = await f.view.findByRole("textbox");
    fireEvent.change(comment, { target: { value: "Only belongs to the first proposal" } });
    // Load the next proposal through its real GET first: navigation must reset even without a loading unmount.
    await act(async () => { await f.queryClient.fetchQuery(changeQuery("rev-2")); });
    await act(async () => { await f.router.navigate({ to: "/review/$id", params: { id: "rev-2" } }); });
    await f.view.findByText("Review rev-2");
    expect(f.view.getByRole("textbox")).not.toBe(comment);
    expect(f.view.getByRole("textbox")).toHaveProperty("value", "");
    expect(f.view.container.querySelector("[data-pb-cached-read]")).toBeNull();
    expect(f.posts).toHaveLength(0);
  });

  it("shows safe pending-auth refusal and retains comment nodes while still inspecting the outcome", async () => {
    let release!: (response: Response) => void; let logoutStarted = false;
    const held = new Promise<Response>((resolve) => { release = resolve; });
    const f = renderDetail(detail({}), { onPost: async (url) => {
      if (url.endsWith("/logout")) { logoutStarted = true; return held; }
      return jsonResponse({});
    } });
    const comment = await f.view.findByRole("textbox");
    fireEvent.change(comment, { target: { value: "Keep review draft" } });
    fireEvent.click(f.view.getByRole("button", { name: "Sign out" }));
    try {
      await waitFor(() => expect(logoutStarted).toBe(true));
      const reads = f.detailReads;
      fireEvent.click(f.view.container.querySelector<HTMLButtonElement>("[data-pb-review-reject]")!);
      await f.view.findByText("Sign-in state changed or is being updated. Check the action's outcome before trying again.");
      await waitFor(() => expect(f.detailReads).toBeGreaterThan(reads));
      expect(f.posts.filter((call) => call.url.includes("/changes/"))).toHaveLength(0);
      expect(f.view.getByRole("textbox")).toBe(comment); expect(comment).toHaveProperty("value", "Keep review draft");
    } finally {
      await act(async () => release(new Response(null, { status: 204 })));
      await waitFor(() => expect(f.view.getByRole("button", { name: "Sign in" })).toHaveProperty("disabled", false));
    }
  });

  it("keeps outcome inspection after one sent review action is refused across a changed session", async () => {
    let release!: (response: Response) => void; let changed = false;
    const held = new Promise<Response>((resolve) => { release = resolve; });
    const f = renderDetail(detail({}), { onPost: () => held,
      onSession: () => jsonResponse(changed ? { ...AUTHED, csrf_token: "replacement-session" } : AUTHED) });
    const comment = await f.view.findByRole("textbox");
    fireEvent.change(comment, { target: { value: "Keep sent review draft" } });
    fireEvent.click(f.view.container.querySelector<HTMLButtonElement>("[data-pb-review-reject]")!);
    try {
      await waitFor(() => expect(f.posts).toHaveLength(1));
      changed = true;
      f.replaceDetail(detail({ status: "CONFLICTED", base_drifted: true }));
    } finally {
      await act(async () => release(jsonResponse({ error: { code: "csrf_failed" } }, 403)));
    }
    await f.view.findByText("Sign-in state changed or is being updated. Check the action's outcome before trying again.");
    await waitFor(() => expect(f.view.container.querySelector("[data-pb-review-drift-banner]")).not.toBeNull());
    expect(f.posts).toHaveLength(1);
    expect(f.view.getByRole("textbox")).toBe(comment); expect(comment).toHaveProperty("value", "Keep sent review draft");
  });

  it("sanitizes unknown review transport errors while inspecting the current detail", async () => {
    const f = renderDetail(detail({}), { onPost: () => { throw new Error("untrusted secret detail"); } });
    await waitFor(() => expect(approveBtn(f.view)?.disabled).toBe(false));
    fireEvent.click(approveBtn(f.view)!);
    await f.view.findByText("Request failed.");
    expect(f.view.queryByText(/untrusted secret/)).toBeNull();
    await waitFor(() => expect(f.detailReads).toBeGreaterThan(1));
  });

  it("renders the SERVER diff verbatim and the rationale as text", async () => {
    const { view } = renderDetail(detail({}));

    await waitFor(() => expect(view.container.querySelector("[data-pb-diff]")).not.toBeNull());
    const kinds = [...view.container.querySelectorAll("[data-pb-diff-line]")].map((el) => el.getAttribute("data-pb-diff-line"));
    expect(kinds).toEqual(["meta", "context", "del", "add"]); // the mocked unified_diff, NOT a client re-derivation
    expect(view.container.querySelector("[data-pb-review-rationale]")?.textContent).toContain("tighten the rollback steps");
  });

  it("names the ROOT the approve would write into, not just the root-relative target_path", async () => {
    const { view } = renderDetail(detail({ root: "docs" }));

    await waitFor(() => expect(view.container.querySelector("[data-pb-review-header]")).not.toBeNull());
    const header = view.container.querySelector("[data-pb-review-header]")!;
    // An approve lands bytes. `target_path` is root-relative and repeats across roots, so a header showing only
    // the path lets an admin approve a change against a repository they never looked at.
    expect(view.container.querySelector("[data-pb-review-root]")?.getAttribute("data-pb-review-root")).toBe("docs");
    expect(view.container.querySelector("[data-pb-review-root]")?.textContent).toBe("Documentation");
    expect(header.textContent).toContain("guides/deploy-guide.md");
  });

  it("a CONFLICTED change shows the drift banner, disables approve, and offers rebase", async () => {
    const { view } = renderDetail(detail({ status: "CONFLICTED", base_drifted: false }));

    await waitFor(() => expect(view.container.querySelector("[data-pb-review-drift-banner]")).not.toBeNull());
    expect(approveBtn(view)?.disabled).toBe(true);
    expect(view.container.querySelector("[data-pb-review-rebase]")).not.toBeNull();
  });

  it("a live-drifted PENDING shows the banner + disabled approve but NO rebase (F3)", async () => {
    const { view } = renderDetail(detail({ status: "PENDING", base_drifted: true }));

    await waitFor(() => expect(view.container.querySelector("[data-pb-review-drift-banner]")).not.toBeNull());
    expect(approveBtn(view)?.disabled).toBe(true);
    expect(view.container.querySelector("[data-pb-review-rebase]")).toBeNull(); // cannot rebase a PENDING
  });

  it("a clean PENDING enables approve and hides the banner", async () => {
    const { view } = renderDetail(detail({ status: "PENDING", base_drifted: false }));

    await waitFor(() => expect(view.container.querySelector("[data-pb-review-approve]")).not.toBeNull());
    expect(approveBtn(view)?.disabled).toBe(false);
    expect(view.container.querySelector("[data-pb-review-drift-banner]")).toBeNull();
  });

  it("clicking Rebase POSTs /rebase, then the refetch flips to PENDING — approve re-enables, rebase disappears", async () => {
    const { view, posts } = renderDetail(detail({ status: "CONFLICTED", base_drifted: false }), {
      onPost: () => jsonResponse({ new_base_hash: "sha256:rebased", unified_diff: "@@ -1 +1 @@\n+ok", status: "PENDING" }),
      nextDetail: detail({ status: "PENDING", base_drifted: false }),
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-review-rebase]")).not.toBeNull());
    fireEvent.click(view.container.querySelector<HTMLButtonElement>("[data-pb-review-rebase]")!);

    await waitFor(() => expect(posts.some((c) => c.url.endsWith(`/changes/${ID}/rebase`))).toBe(true));
    await waitFor(() => expect(view.container.querySelector("[data-pb-review-rebase]")).toBeNull());
    expect(approveBtn(view)?.disabled).toBe(false);
    expect(view.container.querySelector("[data-pb-review-drift-banner]")).toBeNull();
  });

  it("approve POSTs /approve with NO body", async () => {
    const { view, posts } = renderDetail(detail({ status: "PENDING", base_drifted: false }));

    await waitFor(() => expect(approveBtn(view)?.disabled).toBe(false));
    fireEvent.click(approveBtn(view)!);

    await waitFor(() => expect(posts.some((c) => c.url.endsWith(`/changes/${ID}/approve`))).toBe(true));
    const call = posts.find((c) => c.url.endsWith(`/changes/${ID}/approve`))!;
    expect(call.init.method).toBe("POST");
    expect(call.init.body).toBeUndefined(); // F4
  });

  it("reject POSTs /reject with the {comment} body", async () => {
    const { view, posts } = renderDetail(detail({ status: "PENDING", base_drifted: false }), {
      onPost: () => jsonResponse(detail({ status: "REJECTED" })),
    });

    await waitFor(() => expect(view.container.querySelector("[data-pb-review-comment]")).not.toBeNull());
    fireEvent.change(view.container.querySelector<HTMLTextAreaElement>("[data-pb-review-comment]")!, { target: { value: "needs work" } });
    fireEvent.click(view.container.querySelector<HTMLButtonElement>("[data-pb-review-reject]")!);

    await waitFor(() => expect(posts.some((c) => c.url.endsWith(`/changes/${ID}/reject`))).toBe(true));
    const call = posts.find((c) => c.url.endsWith(`/changes/${ID}/reject`))!;
    expect(call.init.body).toBe(JSON.stringify({ comment: "needs work" }));
  });

  it("a disabled-on-drift approve is inert — the click fires no POST", async () => {
    const { view, posts } = renderDetail(detail({ status: "PENDING", base_drifted: true }));

    await waitFor(() => expect(approveBtn(view)?.disabled).toBe(true));
    fireEvent.click(approveBtn(view)!);
    // A genuinely-disabled button dispatches no click handler; no approve POST is ever issued.
    // Matched on the PATHNAME: an absence assertion that tail-matches a raw url disarms itself the day
    // the request grows a query string, and reports green while doing it.
    expect(posts.some((c) => new URL(c.url, "http://x").pathname.endsWith("/approve"))).toBe(false);
  });

  it("a 403 on approve flips the no-access state", async () => {
    const { view } = renderDetail(detail({ status: "PENDING", base_drifted: false }), {
      onPost: () => jsonResponse({ error: { code: "forbidden", message: "nope" } }, 403),
    });

    await waitFor(() => expect(approveBtn(view)?.disabled).toBe(false));
    fireEvent.click(approveBtn(view)!);
    await waitFor(() => expect(view.container.querySelector("[data-pb-review-no-access]")).not.toBeNull());
  });
});
