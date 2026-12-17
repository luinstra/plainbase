import type { QueryClient } from "@tanstack/react-query";
import { useQuery } from "@tanstack/react-query";
import type { ReactNode } from "react";
import {
  createRootRouteWithContext,
  createRoute,
  createRouter,
  notFound,
  redirect,
  useRouterState,
  Link,
  type RouterHistory,
} from "@tanstack/react-router";
import { Admin } from "./components/Admin";
import { EditorPage } from "./components/EditorPage";
import { ErrorView } from "./components/ErrorView";
import { History } from "./components/History";
import { NotFoundView } from "./components/NotFound";
import { DocsPage, FolderLanding, PagePending, PermalinkPage } from "./components/PageView";
import { DiagramView } from "./components/DiagramView";
import { ReviewDetail } from "./components/ReviewDetail";
import { ReviewQueue } from "./components/ReviewQueue";
import { Shell } from "./components/Shell";
import { DiscussionsIndex } from "./components/DiscussionsIndex";
import { DiscussionThread } from "./components/DiscussionThread";
import { ApiError } from "./api/client";
import { sessionQuery, treeQuery } from "./api/queries";
import { entryFor, primaryEntry, rootEntryOfUrl } from "./lib/tree";
import { useFormEntry } from "./lib/useFormEntry";

/**
 * SPA/in-app route table after the shell has loaded (a full HTTP GET / may redirect before React mounts):
 *
 *   /          → anonymous builtin and proxy stay at IndexHome; eligible loaded sessions follow the server-issued primary url
 *   /$         → canonical root-qualified page route; the splat is the by-path key. `?mode=edit` requests the
 *                editor, `?mode=history` the page's history (except on a public install); absent = the clean read view.
 *   /new       → new-page creation (no path exists pre-create — the server mints it)
 *   /p/$       → permalink route, BOTH forms: the rooted `/p/{root}/{id}` the server emits
 *                and the bare `/p/{id}` it still serves. Winners never reach it (the server
 *                302s a permalink → canonical), but a collision loser's permalink serves the
 *                shell (200), so the SPA parses the splat (lib/permalink.ts), fetches by
 *                (root, id) and renders in place.
 *   anything else → 404 view (the server's static fallback returns the shell)
 *
 * /admin, /review and /discussions render the 404 view on a public install (tree `public: true`), whose server
 * does not serve their APIs. For the same reason `?mode=history` renders the page's read view there.
 */
export interface RouterContext {
  queryClient: QueryClient;
}

const rootRoute = createRootRouteWithContext<RouterContext>()({
  component: Shell,
  notFoundComponent: NotFoundView,
});

const indexRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/",
  component: IndexHome,
  beforeLoad: async ({ context }) => {
    let session;
    try { session = await context.queryClient.ensureQueryData(sessionQuery); }
    catch (error) {
      // Auth-off intentionally has no session endpoint. Other failures leave Account recovery at the root.
      if (!(error instanceof ApiError && error.status === 404)) return;
    }
    if (session && session.auth_mode !== "off" && !session.authenticated) return;
    const tree = await context.queryClient.ensureQueryData(treeQuery);
    const primary = primaryEntry(tree.roots);
    if (!primary?.tree.url) throw new Error("The primary root has no server-issued URL");
    throw redirect({ href: primary.tree.url, replace: true });
  },
});

function IndexHome() {
  const session = useQuery(sessionQuery);
  const tree = useQuery({ ...treeQuery, enabled: session.data?.authenticated === true ||
    session.data === undefined && session.error instanceof ApiError && session.error.status === 404 });
  const primary = tree.data ? primaryEntry(tree.data.roots) : null;
  return primary?.tree.url ? <Link to={primary.tree.url} className="text-link underline">Open workspace</Link> :
    <p className="text-sm text-muted">Verify access to view this workspace.</p>;
}

/** The `/$` query mode: `edit` (the editor), `history` (W7 seam), or absent (the read view). */
interface DocsSearch {
  mode?: "edit" | "history";
  property?: "status" | "owner";
}

const splatRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/$",
  component: DocsSplat,
  beforeLoad: ({ location }) => {
    if (location.pathname.startsWith("/discussions/")) throw notFound();
  },
  // A bogus `?mode=foo` coerces to undefined → the read view; never an undefined/blank state (D-1).
  validateSearch: (search: Record<string, unknown>): DocsSearch => {
    const mode = search.mode;
    return mode === "edit" ? { mode, ...(search.property === "status" || search.property === "owner" ? { property: search.property } : {}) } : mode === "history" ? { mode } : {};
  },
});

const browseRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/browse/$",
  component: DiagramView,
});

/**
 * The server's decode-once rule (PB-LINK-1) REJECTS encoded slashes — `%2F` is never a
 * path separator, so a URL carrying one names nothing. `useParams()` has already decoded
 * the splat, erasing the distinction (`foo%2Fbar` → `foo/bar`), so the raw router
 * pathname is checked before the splat is trusted; offenders get the 404 view, never a
 * fetch. The client must not re-derive URL semantics the server forbids (§A4).
 */
function useHasEncodedSlash(): boolean {
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  return /%2f/i.test(pathname);
}

/** Dispatches by mode. Each view owns its page queries and canonical redirects. */
function DocsSplat() {
  const { _splat } = splatRoute.useParams();
  const { mode, property } = splatRoute.useSearch();
  const encodedSlash = useHasEncodedSlash();
  const tree = useQuery(treeQuery);
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const path = _splat ?? "";
  const normalizedPathname = pathname.endsWith("/") && pathname !== "/" ? pathname.slice(0, -1) : pathname;
  const landing = tree.data?.roots.find((entry) => entry.tree.url === normalizedPathname);
  const editPath = mode === "edit" && path && !encodedSlash ? path : null;
  const editAllowed = useFormEntry(editPath, editPath && !tree.isPending
    ? !landing && rootEntryOfUrl(tree.data?.roots ?? [], pathname)?.editable !== false
    : null);
  if (encodedSlash) return <NotFoundView />;
  if (editAllowed) return <EditorPage path={path} property={property} />;
  if (editPath && editAllowed === null) return <PagePending />;
  if (landing?.tree.url) return <FolderLanding url={landing.tree.url} />;
  if (mode === "history" && path) {
    // Fails closed, unlike ClosedOnPublicInstall, because falling back to the page's read view is safe.
    if (!tree.data && !tree.isFetched) return <PagePending />;
    if (tree.data && !tree.data.public) return <History path={path} />;
  }
  return <DocsPage path={path} />;
}

// W7 landed: the per-page history surface (`?mode=history`) is the real `<History>` component
// (./components/History) — the commit list + two-commit unified diff, consuming the W5 read API. The
// dispatcher branch + the `validateSearch` enum were pre-wired by W6, so W7 added only the component.

/** The `/new` search: `?root=` names the document root the create lands in. */
interface NewSearch {
  root?: string;
  folder?: string;
}

const newRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/new",
  component: NewSplat,
  beforeLoad: ({ location }) => rejectTrailingSlash(location.pathname),
  // A non-string `root` coerces to undefined. An unknown name is not decided here: the server owns the registry
  // and answers 400 `invalid_root`, so the client never guesses.
  validateSearch: (search: Record<string, unknown>): NewSearch =>
    ({ ...(typeof search.root === "string" && search.root !== "" ? { root: search.root } : {}),
      ...(typeof search.folder === "string" ? { folder: search.folder } : {}) }),
});

/** Threads the `?root=` search param into the form (the [DocsSplat] shape) — the root the bytes will land in. */
function NewSplat() {
  const { root } = newRoute.useSearch();
  const tree = useQuery(treeQuery);
  const target = root ? entryFor(tree.data?.roots ?? [], root) : primaryEntry(tree.data?.roots ?? []);
  return target?.tree.url ? <FolderLanding url={target.tree.url} /> : <div className="min-h-[60vh]" />;
}

function ClosedOnPublicInstall({ children }: { children: ReactNode }) {
  const tree = useQuery(treeQuery);
  // isFetched, not isPending: a data-less errored query returns to pending on every refetch.
  if (!tree.isFetched) return <PagePending />;
  return tree.data?.public ? <NotFoundView /> : children;
}

const adminRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/admin",
  component: () => <ClosedOnPublicInstall><Admin /></ClosedOnPublicInstall>,
  beforeLoad: ({ location }) => rejectTrailingSlash(location.pathname),
});

const reviewRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/review",
  component: () => <ClosedOnPublicInstall><ReviewQueue /></ClosedOnPublicInstall>,
  beforeLoad: ({ location }) => rejectTrailingSlash(location.pathname),
});

const reviewDetailRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/review/$id",
  component: () => <ClosedOnPublicInstall><ReviewDetailSplat /></ClosedOnPublicInstall>,
  beforeLoad: ({ location }) => rejectTrailingSlash(location.pathname),
});

const discussionsRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/discussions",
  component: () => <ClosedOnPublicInstall><DiscussionsIndex /></ClosedOnPublicInstall>,
  beforeLoad: ({ location }) => rejectDiscussionAddress(location.pathname),
});

const discussionsRootRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/discussions/$root",
  component: () => <ClosedOnPublicInstall><DiscussionsRootSplat /></ClosedOnPublicInstall>,
  beforeLoad: ({ location }) => rejectDiscussionAddress(location.pathname),
});

function DiscussionsRootSplat() {
  const { root } = discussionsRootRoute.useParams();
  return <DiscussionsIndex root={root} />;
}

const discussionDetailRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/discussions/$root/$id",
  component: () => <ClosedOnPublicInstall><DiscussionDetailSplat /></ClosedOnPublicInstall>,
  beforeLoad: ({ location }) => rejectDiscussionAddress(location.pathname),
});

function DiscussionDetailSplat() {
  const { root, id } = discussionDetailRoute.useParams();
  return <DiscussionThread key={`${root}/${id}`} root={root} id={id} />;
}

function rejectDiscussionAddress(pathname: string): void {
  rejectTrailingSlash(pathname);
  if (/%2f/i.test(pathname)) throw notFound();
  try {
    decodeURIComponent(pathname);
  } catch {
    throw notFound();
  }
}

function ReviewDetailSplat() {
  const { id } = reviewDetailRoute.useParams();
  return <ReviewDetail id={id} />;
}

/** The server deliberately rejects trailing-slash spellings of exact SPA routes with a 404 shell. */
function rejectTrailingSlash(pathname: string): void {
  if (pathname.endsWith("/")) throw notFound();
}

const permalinkRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/p/$",
  component: PermalinkSplat,
});

function PermalinkSplat() {
  const { _splat } = permalinkRoute.useParams();
  const encodedSlash = useHasEncodedSlash();
  // Ids are ASCII/hyphens — an encoded slash here would have 400'd on the server route.
  if (encodedSlash) return <NotFoundView />;
  return <PermalinkPage splat={_splat ?? ""} />;
}

const routeTree = rootRoute.addChildren([
  indexRoute,
  browseRoute,
  splatRoute,
  newRoute,
  adminRoute,
  reviewRoute,
  reviewDetailRoute,
  discussionsRoute,
  discussionsRootRoute,
  discussionDetailRoute,
  permalinkRoute,
]);

/** [history] is injectable for tests (memory history); the app default is browser history. */
export function createAppRouter(queryClient: QueryClient, history?: RouterHistory) {
  return createRouter({
    routeTree,
    history,
    context: { queryClient },
    defaultPreload: "intent",
    // Per-match branded boundary: a route render crash keeps the Shell mounted and auto-resets
    // on the next navigation (vs the global backstop, which unmounts everything unbranded).
    defaultErrorComponent: ErrorView,
    scrollRestoration: true,
  });
}

declare module "@tanstack/react-router" {
  interface Register {
    router: ReturnType<typeof createAppRouter>;
  }
}
