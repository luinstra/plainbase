import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { act, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { sessionQuery, treeQuery } from "../api/queries";
import type { RootTree, TreeResponse } from "../api/types";

let createAppRouter: typeof import("../router").createAppRouter;

beforeEach(async () => {
  vi.resetModules();
  ({ createAppRouter } = await import("../router"));
  for (const href of [GENERIC, ...DEFAULT, CUSTOM]) {
    const element = document.createElement("link");
    element.rel = "stylesheet";
    element.setAttribute("href", href);
    document.head.append(element);
  }
});

afterEach(() => {
  for (const element of document.head.querySelectorAll("link")) element.remove();
  document.documentElement.removeAttribute("data-pb-root");
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  localStorage.clear();
});

const GENERIC = "/plainbase-theme-generic.css";
const CUSTOM = "/_plainbase/custom.css";
const DEFAULT = ["/_plainbase/theme-light.css", "/_plainbase/theme-dark.css"];
const PAPER = ["/_plainbase/theme-paper-light.css", "/_plainbase/theme-paper-dark.css"];
const INK = ["/_plainbase/theme-ink-light.css", "/_plainbase/theme-ink-dark.css"];
const ANON_SESSION = { authenticated: false, username: null, csrf_token: null, auth_mode: "off" };

function docsRoot(theme?: string): RootTree {
  return { root: "docs", available: true, editable: true, primary: true, ...(theme ? { theme } : {}),
    tree: { type: "folder", name: "", title: null, description: null, path: "", url: "/docs", page_count: 0, children: [] } };
}

const plainTree: TreeResponse = { roots: [docsRoot()] };
const themedTree: TreeResponse = { roots: [docsRoot("ink")], themes: ["paper", "ink"] };

function sheets() {
  return [...document.head.querySelectorAll("link")].map((link) => [link.getAttribute("href"), link.getAttribute("media")]);
}

/** The default pair still applied, with the target pair staged after it. */
function staged([light, dark]: string[]) {
  return [[GENERIC, null], [DEFAULT[0], null], [light, "print"], [DEFAULT[1], null], [dark, "print"], [CUSTOM, null]];
}

function denyStorage(): never {
  throw new DOMException("denied", "SecurityError");
}

/** Renders the app at a root landing; every request stays in flight, so the tree is only what the test seeds. */
function renderShell(tree?: TreeResponse) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  queryClient.setQueryData(sessionQuery.queryKey, ANON_SESSION);
  if (tree) queryClient.setQueryData(treeQuery.queryKey, tree);
  vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>(() => {})));
  const router = createAppRouter(queryClient, createMemoryHistory({ initialEntries: ["/docs"] }));
  const view = render(<QueryClientProvider client={queryClient}><RouterProvider router={router} /></QueryClientProvider>);
  const menu = () => view.container.querySelector<HTMLSelectElement>("[data-pb-theme-menu]");
  return { view, queryClient, menu };
}

describe("the reader's theme choice", () => {
  it("renders no theme menu without a catalog, and still renders the display mode toggle", async () => {
    const { view, queryClient, menu } = renderShell();
    await waitFor(() => expect(view.container.querySelector("[data-pb-theme-toggle]")).not.toBeNull());
    expect(menu(), "no tree data").toBeNull();
    act(() => { queryClient.setQueryData(treeQuery.queryKey, plainTree); });
    await waitFor(() => expect(document.documentElement.getAttribute("data-pb-root")).toBe("docs"));
    expect(menu(), "a loaded tree without themes").toBeNull();
    expect(view.container.querySelector("[data-pb-theme-toggle]")).not.toBeNull();
  });

  it("targets the install default for a stored choice once a tree without themes has loaded", async () => {
    localStorage.setItem("pb-theme-name", "paper");
    renderShell(plainTree);
    await waitFor(() => expect(document.documentElement.getAttribute("data-pb-root")).toBe("docs"));
    expect(sheets()).toEqual([[GENERIC, null], [DEFAULT[0], null], [DEFAULT[1], null], [CUSTOM, null]]);
  });

  it("shows a stored choice in the menu once the tree arrives", async () => {
    localStorage.setItem("pb-theme-name", "paper");
    const { view, queryClient, menu } = renderShell();
    await waitFor(() => expect(view.container.querySelector("[data-pb-theme-toggle]")).not.toBeNull());
    expect(menu(), "no tree data").toBeNull();
    act(() => { queryClient.setQueryData(treeQuery.queryKey, themedTree); });
    await waitFor(() => expect(menu()?.value).toBe("paper"));
  });

  it("lists Site theme and then each catalog name", async () => {
    const { menu } = renderShell(themedTree);
    await waitFor(() => expect(menu()).not.toBeNull());
    expect(menu()!.getAttribute("aria-label")).toBe("Theme");
    expect([...menu()!.options].map((option) => [option.value, option.textContent]))
      .toEqual([["", "Site theme"], ["paper", "Paper"], ["ink", "Ink"]]);
  });

  it("labels each name by its hyphen-separated words, capitalised, and spells GitHub its own way", async () => {
    const { menu } = renderShell({ roots: [docsRoot()], themes: ["plainbase", "da-one", "github", "x2-ink-dark"] });
    await waitFor(() => expect(menu()).not.toBeNull());
    expect([...menu()!.options].map((option) => [option.value, option.textContent])).toEqual([
      ["", "Site theme"], ["plainbase", "Plainbase"], ["da-one", "Da One"], ["github", "GitHub"], ["x2-ink-dark", "X2 Ink Dark"],
    ]);
  });

  it("stores a chosen name, targets its pair and shows it", async () => {
    const { menu } = renderShell(themedTree);
    await waitFor(() => expect(menu()).not.toBeNull());
    fireEvent.change(menu()!, { target: { value: "paper" } });
    expect.soft(localStorage.getItem("pb-theme-name"), "the choice is stored").toBe("paper");
    expect.soft(sheets(), "the chosen pair is targeted").toEqual(staged(PAPER));
    expect(menu()!.value, "the menu shows the choice").toBe("paper");
  });

  it("removes the stored choice and returns to the root's theme when Site theme is chosen", async () => {
    localStorage.setItem("pb-theme-name", "paper");
    const { menu } = renderShell(themedTree);
    await waitFor(() => expect(menu()?.value).toBe("paper"));
    fireEvent.change(menu()!, { target: { value: "" } });
    expect.soft(localStorage.getItem("pb-theme-name"), "the stored choice is removed").toBeNull();
    expect.soft(sheets(), "the root's theme is targeted").toEqual(staged(INK));
    expect(menu()!.selectedOptions[0].textContent, "the menu shows Site theme").toBe("Site theme");
  });

  it("targets a stored choice over the root's theme", async () => {
    localStorage.setItem("pb-theme-name", "paper");
    renderShell(themedTree);
    await waitFor(() => expect(document.documentElement.getAttribute("data-pb-root")).toBe("docs"));
    expect(sheets()).toEqual(staged(PAPER));
  });

  it("targets a stored choice before the tree has loaded", async () => {
    localStorage.setItem("pb-theme-name", "paper");
    const { view } = renderShell();
    await waitFor(() => expect(view.container.querySelector("[data-pb-theme-toggle]")).not.toBeNull());
    expect(sheets()).toEqual(staged(PAPER));
  });

  it("falls back to the root's theme for a stored choice the catalog lacks, deletes it and shows Site theme", async () => {
    localStorage.setItem("pb-theme-name", "gone");
    const { menu } = renderShell(themedTree);
    await waitFor(() => expect(menu()).not.toBeNull());
    expect.soft(sheets(), "the root's theme is targeted").toEqual(staged(INK));
    expect.soft(localStorage.getItem("pb-theme-name"), "the stored choice is deleted").toBeNull();
    expect(menu()!.selectedOptions[0].textContent, "the menu shows Site theme").toBe("Site theme");
  });

  it("requests a stored name outside the name shape percent-encoded while the catalog is unknown", async () => {
    localStorage.setItem("pb-theme-name", "Paper Ink/2");
    const { view } = renderShell();
    await waitFor(() => expect(view.container.querySelector("[data-pb-theme-toggle]")).not.toBeNull());
    expect(sheets()).toEqual(staged(["/_plainbase/theme-Paper%20Ink%2F2-light.css", "/_plainbase/theme-Paper%20Ink%2F2-dark.css"]));
  });

  it("targets the install default for a stored name the URL cannot carry while the catalog is unknown", async () => {
    localStorage.setItem("pb-theme-name", "\ud800");
    const { view } = renderShell();
    await waitFor(() => expect(view.container.querySelector("[data-pb-theme-toggle]")).not.toBeNull());
    expect(sheets()).toEqual([[GENERIC, null], [DEFAULT[0], null], [DEFAULT[1], null], [CUSTOM, null]]);
  });

  it("keeps a chosen name until reload when storage refuses it", async () => {
    const { menu } = renderShell(themedTree);
    await waitFor(() => expect(menu()).not.toBeNull());
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(denyStorage);
    fireEvent.change(menu()!, { target: { value: "paper" } });
    expect.soft(localStorage.getItem("pb-theme-name"), "nothing is stored").toBeNull();
    expect.soft(sheets(), "the chosen pair is targeted").toEqual(staged(PAPER));
    expect(menu()!.value, "the menu shows the choice").toBe("paper");
  });

  it("keeps showing and targeting its first read when another tab stores a different choice", async () => {
    localStorage.setItem("pb-theme-name", "paper");
    const { view, menu } = renderShell(themedTree);
    await waitFor(() => expect(menu()?.value).toBe("paper"));
    localStorage.setItem("pb-theme-name", "ink");
    const toggle = view.container.querySelector("[data-pb-theme-toggle]")!;
    fireEvent.click(toggle);
    expect.soft(toggle.getAttribute("aria-label"), "the toggle re-rendered").toBe("Switch to light mode");
    expect.soft(menu()!.value, "the menu shows the first read").toBe("paper");
    expect(sheets(), "the first read's pair is targeted").toEqual(staged(PAPER));
  });
});
