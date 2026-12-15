import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fakeSystem } from "./displayModeTestSupport";

let theme: typeof import("../theme");
let system: ReturnType<typeof fakeSystem>;

beforeEach(async () => {
  vi.resetModules();
  system = fakeSystem();
  vi.stubGlobal("matchMedia", system.matchMedia);
  theme = await import("../theme");
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  localStorage.clear();
  delete document.documentElement.dataset.theme;
});

function denyStorage(): never {
  throw new DOMException("denied", "SecurityError");
}

const GENERIC = "/plainbase-theme-generic.css";
const CUSTOM = "/_plainbase/custom.css";
const DEFAULT = ["/_plainbase/theme-light.css", "/_plainbase/theme-dark.css"];
const PAPER = ["/_plainbase/theme-paper-light.css", "/_plainbase/theme-paper-dark.css"];
const INK = ["/_plainbase/theme-ink-light.css", "/_plainbase/theme-ink-dark.css"];

function sheets() {
  return [...document.head.querySelectorAll("link")].map((link) => [link.getAttribute("href"), link.getAttribute("media")]);
}

function applied([light, dark]: string[]) {
  return [[GENERIC, null], [light, null], [dark, null], [CUSTOM, null]];
}

function staged([light, dark]: string[], [nextLight, nextDark]: string[]) {
  return [[GENERIC, null], [light, null], [nextLight, "print"], [dark, null], [nextDark, "print"], [CUSTOM, null]];
}

function link(href: string) {
  return document.head.querySelector<HTMLLinkElement>(`link[href="${href}"]`);
}

function fire(type: "load" | "error", ...targets: Array<HTMLLinkElement | null>) {
  for (const target of targets) target?.dispatchEvent(new Event(type));
}

describe("display mode resolution", () => {
  it("applyDisplayMode swaps only the data-theme attribute", () => {
    theme.applyDisplayMode("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    theme.applyDisplayMode("light");
    expect(document.documentElement.dataset.theme).toBeUndefined();
  });

  it("a stored preference overrides the system default", () => {
    localStorage.setItem("pb-theme", "dark");
    expect(theme.resolveDisplayMode()).toBe("dark");
    system.matches = true;
    localStorage.setItem("pb-theme", "light");
    expect(theme.resolveDisplayMode()).toBe("light");
  });

  it("follows a dark system preference without a stored choice", () => {
    system.matches = true;
    expect(theme.resolveDisplayMode()).toBe("dark");
  });

  it("follows the dark system preference when reading storage fails", () => {
    system.matches = true;
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(denyStorage);
    expect(theme.resolveDisplayMode()).toBe("dark");
  });

  it("keeps a toggled choice when a failed write leaves older storage readable", () => {
    localStorage.setItem("pb-theme", "light");
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(denyStorage);
    expect.soft(theme.toggleDisplayMode()).toBe("dark");
    expect.soft(theme.resolveDisplayMode()).toBe("dark");
    expect(localStorage.getItem("pb-theme")).toBe("light");
  });

  it("alternates repeated toggles when persistence fails", () => {
    localStorage.setItem("pb-theme", "light");
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(denyStorage);
    expect.soft(theme.toggleDisplayMode()).toBe("dark");
    expect.soft(theme.toggleDisplayMode()).toBe("light");
  });

  it("falls back to light when the system preference query throws", () => {
    system.throws = true;
    expect(theme.resolveDisplayMode()).toBe("light");
  });

  it("falls back to light when the system preference API is absent", () => {
    vi.stubGlobal("matchMedia", undefined);
    expect(theme.resolveDisplayMode()).toBe("light");
  });

  it("keeps a stored dark choice when the system preference query throws", () => {
    localStorage.setItem("pb-theme", "dark");
    system.throws = true;
    expect(theme.resolveDisplayMode()).toBe("dark");
  });

  it("persists explicit toggles when storage is writable", () => {
    localStorage.setItem("pb-theme", "light");
    expect(theme.toggleDisplayMode()).toBe("dark");
    expect(localStorage.getItem("pb-theme")).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(theme.toggleDisplayMode()).toBe("light");
    expect(localStorage.getItem("pb-theme")).toBe("light");
    expect(document.documentElement.dataset.theme).toBeUndefined();
  });

  it("keeps toggles in memory when storage is disabled", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(denyStorage);
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(denyStorage);
    expect(theme.resolveDisplayMode()).toBe("light");
    expect(theme.toggleDisplayMode()).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(theme.toggleDisplayMode()).toBe("light");
    expect(document.documentElement.dataset.theme).toBeUndefined();
  });
});

describe("definition pair swap", () => {
  beforeEach(() => {
    for (const href of [GENERIC, ...DEFAULT, CUSTOM]) {
      const element = document.createElement("link");
      element.rel = "stylesheet";
      element.setAttribute("href", href);
      document.head.append(element);
    }
  });

  afterEach(() => {
    for (const element of document.head.querySelectorAll("link")) element.remove();
  });

  it("keeps the old pair applied and both new links staged after only one has loaded", () => {
    theme.setThemePair(["paper"], "paper");
    fire("load", link(PAPER[0]));
    expect(sheets()).toEqual(staged(DEFAULT, PAPER));
  });

  it("leaves exactly the new pair, unstaged and before custom.css, once both have loaded", () => {
    theme.setThemePair(["paper"], "paper");
    fire("load", ...PAPER.map(link));
    expect(sheets()).toEqual(applied(PAPER));
  });

  it("keeps the old pair when the light sheet loads and the dark sheet fails", () => {
    theme.setThemePair(["paper"], "paper");
    fire("load", link(PAPER[0]));
    expect(sheets()).toEqual(staged(DEFAULT, PAPER));
    fire("error", link(PAPER[1]));
    expect(sheets()).toEqual(applied(DEFAULT));
  });

  it("keeps the old pair when the dark sheet loads and the light sheet fails", () => {
    theme.setThemePair(["paper"], "paper");
    fire("load", link(PAPER[1]));
    expect(sheets()).toEqual(staged(DEFAULT, PAPER));
    fire("error", link(PAPER[0]));
    expect(sheets()).toEqual(applied(DEFAULT));
  });

  it("replaces pending links for a newer target and ignores their later load", () => {
    theme.setThemePair(["paper", "ink"], "paper");
    const stale = PAPER.map(link);
    theme.setThemePair(["paper", "ink"], "ink");
    expect(sheets()).toEqual(staged(DEFAULT, INK));
    fire("load", ...stale);
    expect(sheets()).toEqual(staged(DEFAULT, INK));
  });

  it("drops a pending pair when the target returns to the default before either load", () => {
    const subscriber = vi.fn();
    theme.subscribeDisplayMode(subscriber);
    theme.setThemePair(["paper"], "paper");
    const stale = PAPER.map(link);
    expect(sheets()).toEqual(staged(DEFAULT, PAPER));
    theme.setThemePair(["paper"], undefined);
    expect(sheets()).toEqual(applied(DEFAULT));
    fire("load", ...stale);
    expect(sheets()).toEqual(applied(DEFAULT));
    expect(subscriber).not.toHaveBeenCalled();
  });

  it("adds no link and notifies nobody for the same target, pending or applied", () => {
    const subscriber = vi.fn();
    theme.subscribeDisplayMode(subscriber);
    theme.setThemePair(["paper"], "paper");
    const [light, dark] = PAPER.map(link);
    theme.setThemePair(["paper"], "paper");
    expect(sheets()).toEqual(staged(DEFAULT, PAPER));
    expect(link(PAPER[0])).toBe(light);
    expect(link(PAPER[1])).toBe(dark);
    expect(subscriber).not.toHaveBeenCalled();
    fire("load", light, dark);
    subscriber.mockClear();
    theme.setThemePair(["paper"], "paper");
    expect(sheets()).toEqual(applied(PAPER));
    expect(link(PAPER[0])).toBe(light);
    expect(link(PAPER[1])).toBe(dark);
    expect(subscriber).not.toHaveBeenCalled();
  });

  it("does not request a failed target again until the target changes", () => {
    theme.setThemePair(["paper"], "paper");
    expect(sheets()).toEqual(staged(DEFAULT, PAPER));
    fire("error", link(PAPER[0]));
    theme.setThemePair(["paper"], "paper");
    expect(sheets()).toEqual(applied(DEFAULT));
    theme.setThemePair(["paper"], undefined);
    theme.setThemePair(["paper"], "paper");
    expect(sheets()).toEqual(staged(DEFAULT, PAPER));
  });

  it("requests a failed target again once another target was staged in between", () => {
    theme.setThemePair(["paper", "ink"], "paper");
    fire("error", link(PAPER[0]));
    theme.setThemePair(["paper", "ink"], "ink");
    theme.setThemePair(["paper", "ink"], "paper");
    expect(sheets()).toEqual(staged(DEFAULT, PAPER));
  });

  it("returns to the two default hrefs on leaving a themed root for /review", () => {
    theme.setThemePair(["paper"], "paper");
    fire("load", ...PAPER.map(link));
    expect(sheets()).toEqual(applied(PAPER));
    theme.setThemePair(["paper"], undefined);
    expect(sheets()).toEqual(staged(PAPER, DEFAULT));
    fire("load", ...DEFAULT.map(link));
    expect(sheets()).toEqual(applied(DEFAULT));
  });

  it("notifies a subscriber once, after the swap step and not before", () => {
    const seen: unknown[] = [];
    theme.subscribeDisplayMode(() => seen.push(sheets()));
    theme.setThemePair(["paper"], "paper");
    fire("load", link(PAPER[0]));
    expect(seen).toEqual([]);
    fire("load", link(PAPER[1]));
    expect(seen).toEqual([applied(PAPER)]);
  });
});
