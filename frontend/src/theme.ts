export type DisplayMode = "light" | "dark";

const STORAGE_KEY = "pb-theme";
const SYSTEM_QUERY = "(prefers-color-scheme: dark)";

let sessionMode: DisplayMode | undefined;
let currentMode: DisplayMode | undefined;
const subscribers = new Set<() => void>();
let stopSystemListener: (() => void) | undefined;

/**
 * Resolves fresh: an explicit session choice wins even when persistence failed.
 * index.html carries a pre-paint twin of this rule; display-mode-parity.test.ts keeps the two in step.
 */
export function resolveDisplayMode(): DisplayMode {
  if (sessionMode !== undefined) return sessionMode;
  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    if (stored === "light" || stored === "dark") return stored;
  } catch {
    // Unreadable storage still permits the system preference.
  }
  try {
    return window.matchMedia(SYSTEM_QUERY).matches ? "dark" : "light";
  } catch {
    return "light";
  }
}

/** The stable snapshot changes only through an owner update after its first read. */
export function getDisplayMode(): DisplayMode {
  return currentMode ??= resolveDisplayMode();
}

export function applyDisplayMode(mode: DisplayMode): void {
  if (mode === "dark") {
    document.documentElement.dataset.theme = "dark";
  } else {
    delete document.documentElement.dataset.theme;
  }
}

function updateDisplayMode(projectUnchanged = false): void {
  const previous = getDisplayMode();
  const next = resolveDisplayMode();
  if (next === previous) {
    if (projectUnchanged) applyDisplayMode(next);
    return;
  }
  currentMode = next;
  // Subscribers sample computed styles, so projection precedes notification.
  applyDisplayMode(next);
  for (const subscriber of [...subscribers]) subscriber();
}

/** Puts the current root on `<html>` for root-scoped custom CSS; only a change notifies subscribers. */
export function setThemeRoot(root: string | undefined): void {
  const html = document.documentElement;
  if (html.getAttribute("data-pb-root") === (root ?? null)) return;
  if (root === undefined) html.removeAttribute("data-pb-root");
  else html.setAttribute("data-pb-root", root);
  for (const subscriber of [...subscribers]) subscriber();
}

const CHOICE_KEY = "pb-theme-name";
// `null` is no choice; `undefined` means storage has not been read yet.
let sessionChoice: string | null | undefined;

/** The reader's chosen pair name; a value the URL cannot carry is no choice. */
export function getThemeChoice(): string | undefined {
  let choice = sessionChoice;
  if (choice === undefined) {
    try {
      choice = sessionChoice = localStorage.getItem(CHOICE_KEY);
    } catch {
      return undefined;
    }
  }
  if (!choice) return undefined;
  try {
    encodeURIComponent(choice);
  } catch {
    return undefined;
  }
  return choice;
}

function storeChoice(name: string | undefined): void {
  sessionChoice = name ?? null;
  try {
    if (name === undefined) localStorage.removeItem(CHOICE_KEY);
    else localStorage.setItem(CHOICE_KEY, name);
  } catch {
    // The session choice survives until reload when storage is unavailable.
  }
}

/** Stores the reader's choice, `undefined` for the site's theme, and applies the pair it puts in effect. */
export function setThemeChoice(name: string | undefined): void {
  storeChoice(name);
  setThemePair(lastThemes, lastRootTheme);
}

/** The reader's choice when the catalog is unknown or lists it, else the root's theme when listed, else the install default. */
function effectivePair(themes: readonly string[] | undefined, rootTheme: string | undefined, choice: string | undefined): string | undefined {
  if (choice !== undefined && (themes === undefined || themes.includes(choice))) return choice;
  return themes?.find((name) => name === rootTheme);
}

const MODES: DisplayMode[] = ["light", "dark"];
let lastThemes: readonly string[] | undefined;
let lastRootTheme: string | undefined;
let appliedLinks: HTMLLinkElement[] | undefined;
let pendingLinks: HTMLLinkElement[] | undefined;
let failedHref: string | undefined;

/** A pair is keyed by its href; `undefined` is the install default the static links deliver. */
function definitionHref(pair: string | undefined, mode: DisplayMode): string {
  return pair === undefined ? `/_plainbase/theme-${mode}.css` : `/_plainbase/theme-${encodeURIComponent(pair)}-${mode}.css`;
}

function defaultLinks(): HTMLLinkElement[] | undefined {
  const links = MODES.map((mode) =>
    document.querySelector<HTMLLinkElement>(`link[rel="stylesheet"][href="${definitionHref(undefined, mode)}"]`));
  return links.every((link): link is HTMLLinkElement => link !== null) ? links : undefined;
}

function dropPending(): void {
  for (const link of pendingLinks ?? []) link.remove();
  pendingLinks = undefined;
}

/**
 * Points the two definition links at the effective pair; `themes` is `undefined` while the catalog is unknown.
 * The applied pair stays until both new sheets have loaded, and stays if either fails.
 */
export function setThemePair(themes: readonly string[] | undefined, rootTheme: string | undefined): void {
  lastThemes = themes;
  lastRootTheme = rootTheme;
  const choice = getThemeChoice();
  const pair = effectivePair(themes, rootTheme, choice);
  // A known catalog lacks the choice: forget it, so cold loads stop requesting two missing sheets.
  if (choice !== undefined && pair !== choice) storeChoice(undefined);
  const target = definitionHref(pair, "light");
  if (pendingLinks?.[0].getAttribute("href") === target) return;
  const applied = appliedLinks ??= defaultLinks();
  if (!applied) return;
  if (applied[0].getAttribute("href") === target) {
    dropPending();
    failedHref = undefined;
    return;
  }
  if (failedHref === target) return;
  dropPending();
  failedHref = undefined;

  let loaded = 0;
  const settle = (event: Event) => {
    if (pendingLinks !== links) return;
    if (event.type === "error") {
      dropPending();
      failedHref = target;
      return;
    }
    if (++loaded < links.length) return;
    for (const link of links) {
      link.removeAttribute("media");
      link.removeEventListener("error", settle);
    }
    for (const link of applied) link.remove();
    appliedLinks = links;
    pendingLinks = undefined;
    for (const subscriber of [...subscribers]) subscriber();
  };
  const links = MODES.map((mode, index) => {
    const link = document.createElement("link");
    link.rel = "stylesheet";
    // A non-matching media query still fetches and fires load, without applying the sheet.
    link.media = "print";
    link.setAttribute("href", definitionHref(pair, mode));
    link.addEventListener("load", settle, { once: true });
    link.addEventListener("error", settle, { once: true });
    applied[index].after(link);
    return link;
  });
  pendingLinks = links;
}

function handleSystemChange(): void {
  updateDisplayMode();
}

function listenToSystem(): (() => void) | undefined {
  try {
    const media = window.matchMedia(SYSTEM_QUERY);
    media.addEventListener("change", handleSystemChange);
    return () => media.removeEventListener("change", handleSystemChange);
  } catch {
    // Listener availability cannot override a stored or session choice.
  }
}

export function subscribeDisplayMode(callback: () => void): () => void {
  const notify = () => callback();
  const first = subscribers.size === 0;
  if (first) {
    // Resync before registering the new callback: subscribing must not call it.
    updateDisplayMode(true);
    stopSystemListener = listenToSystem();
  }
  subscribers.add(notify);
  let active = true;
  return () => {
    if (!active) return;
    active = false;
    subscribers.delete(notify);
    if (subscribers.size === 0) {
      stopSystemListener?.();
      stopSystemListener = undefined;
    }
  };
}

export function toggleDisplayMode(): DisplayMode {
  const next: DisplayMode = getDisplayMode() === "dark" ? "light" : "dark";
  sessionMode = next;
  try {
    localStorage.setItem(STORAGE_KEY, next);
  } catch {
    // The session choice survives until reload when storage is unavailable.
  }
  updateDisplayMode();
  return getDisplayMode();
}
