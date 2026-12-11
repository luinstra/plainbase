import { subscribeDisplayMode } from "../theme";

type MermaidInstance = typeof import("mermaid").default;
type MermaidLibraries = {
  mermaid: MermaidInstance;
  toMermaidColor: (color: string) => string;
};

const MAX_SOURCE_LENGTH = 50000;
const MAX_EDGES = 500;
// How long queued source stays hidden. A cold chunk load and render normally finish well inside it;
// after it a stalled render (an image that never loads holds the shared queue) shows readable source.
// It runs from a block's first schedule, so late diagrams on a busy page may show source briefly
// before their SVG.
export const PENDING_SOURCE_HIDE_MS = 3000;

const SECURE_CONFIG_KEYS = [
  "secure",
  "securityLevel",
  "startOnLoad",
  "maxTextSize",
  "suppressErrorRendering",
  "maxEdges",
  "theme",
  "themeCSS",
  "themeVariables",
  "fontFamily",
  "altFontFamily",
  "fontSize",
  "htmlLabels",
  "dompurifyConfig",
];

let mermaidImport: Promise<MermaidLibraries> | undefined;
let renderSequence = 0;
let renderQueue: Promise<void> = Promise.resolve();

function loadMermaid(): Promise<MermaidLibraries> {
  if (mermaidImport) return mermaidImport;
  const loading = Promise.all([import("mermaid"), import("./mermaidColor")])
    .then(([{ default: mermaid }, { toMermaidColor }]) => ({ mermaid, toMermaidColor }));
  mermaidImport = loading;
  void loading.catch(() => {
    if (mermaidImport === loading) mermaidImport = undefined;
  });
  return loading;
}

function enqueueRender(job: () => Promise<void>): Promise<void> {
  const queued = renderQueue.then(job, job);
  renderQueue = queued.then(
    () => undefined,
    () => undefined,
  );
  return queued;
}

function mermaidSource(pre: HTMLElement): string {
  return pre.querySelector<HTMLElement>("code.language-mermaid")?.textContent ?? "";
}

function findMermaidBlocks(container: HTMLElement): HTMLElement[] {
  return [...container.querySelectorAll<HTMLElement>("pre > code.language-mermaid")]
    .map((code) => code.parentElement)
    .filter((pre): pre is HTMLElement => pre !== null);
}

function themeConfig(convert: (color: string) => string): Parameters<MermaidInstance["initialize"]>[0] {
  const fontFamily =
    getComputedStyle(document.body).fontFamily || "IBM Plex Sans, ui-sans-serif, system-ui, sans-serif";
  const fontSize = Number.parseFloat(getComputedStyle(document.body).fontSize) || 16;
  const probe = document.createElement("span");
  probe.dataset.pbMermaidProbe = "true";
  probe.style.position = "absolute";
  probe.style.visibility = "hidden";
  document.body.appendChild(probe);
  try {
    const [background, raised, border, strongBorder, link, text, nodeBackground, nodeBorder, shadow, nodeText] = [
      "--pb-surface",
      "--pb-surface-raised",
      "--pb-border",
      "--pb-border-strong",
      "--pb-link",
      "--pb-text",
      "--pb-diagram-node-bg",
      "--pb-diagram-node-border",
      "--pb-diagram-shadow",
      "--pb-diagram-node-text",
    ].map((token) => {
      probe.style.backgroundColor = `var(${token})`;
      return convert(getComputedStyle(probe).backgroundColor);
    });

    return {
      secure: SECURE_CONFIG_KEYS,
      securityLevel: "strict",
      startOnLoad: false,
      maxTextSize: MAX_SOURCE_LENGTH,
      suppressErrorRendering: true,
      maxEdges: MAX_EDGES,
      theme: "base",
      themeCSS: "",
      themeVariables: {
        darkMode: document.documentElement.dataset.theme === "dark",
        dropShadow: `drop-shadow(0 2px 3px ${shadow})`,
        useGradient: false,
        background,
        primaryColor: nodeBackground,
        primaryTextColor: nodeText,
        primaryBorderColor: nodeBorder,
        lineColor: link,
        secondaryColor: background,
        secondaryTextColor: text,
        secondaryBorderColor: strongBorder,
        tertiaryColor: raised,
        tertiaryTextColor: nodeText,
        tertiaryBorderColor: border,
        mainBkg: nodeBackground,
        nodeBorder,
        clusterBkg: background,
        clusterBorder: strongBorder,
        textColor: text,
        titleColor: text,
        edgeLabelBackground: background,
        nodeTextColor: nodeText,
        fontFamily,
        fontSize: `${fontSize}px`,
      },
      fontFamily,
      altFontFamily: fontFamily,
      fontSize,
      htmlLabels: false,
    };
  } finally {
    probe.remove();
  }
}

function clearBlock(pre: HTMLElement, rendered: Map<HTMLElement, HTMLElement>, failures: Map<HTMLElement, HTMLElement>): void {
  rendered.get(pre)?.remove();
  failures.get(pre)?.remove();
  rendered.delete(pre);
  failures.delete(pre);
  pre.hidden = false;
}

function showFailure(
  pre: HTMLElement,
  rendered: Map<HTMLElement, HTMLElement>,
  failures: Map<HTMLElement, HTMLElement>,
): void {
  rendered.get(pre)?.remove();
  rendered.delete(pre);
  pre.hidden = false;
  if (failures.has(pre)) return;
  const notice = document.createElement("p");
  notice.className = "pb-mermaid-error";
  notice.setAttribute("role", "status");
  notice.textContent = "This diagram could not be rendered; the source is shown above.";
  pre.insertAdjacentElement("afterend", notice);
  failures.set(pre, notice);
}

function renderBlock(
  pre: HTMLElement,
  isCurrent: () => boolean,
  rendered: Map<HTMLElement, HTMLElement>,
  failures: Map<HTMLElement, HTMLElement>,
  scratches: Set<HTMLElement>,
): Promise<void> {
  let scratch: HTMLDivElement | undefined;
  return (async () => {
    if (!isCurrent()) return;
    const source = mermaidSource(pre);
    if (source.length > MAX_SOURCE_LENGTH) {
      showFailure(pre, rendered, failures);
      return;
    }
    try {
      const { mermaid, toMermaidColor } = await loadMermaid();
      if (!isCurrent()) return;

      scratch = document.createElement("div");
      scratch.dataset.pbMermaidScratch = "true";
      scratch.style.position = "absolute";
      scratch.style.left = "-100000px";
      scratch.style.top = "0";
      scratch.style.width = "1024px";
      scratch.style.visibility = "hidden";
      document.body.appendChild(scratch);
      scratches.add(scratch);

      mermaid.initialize(themeConfig(toMermaidColor));
      if (!isCurrent()) return;
      const { svg } = await mermaid.render(`pb-mermaid-${++renderSequence}`, source, scratch);
      if (!isCurrent()) return;

      const diagram = document.createElement("div");
      diagram.className = "pb-mermaid";
      diagram.tabIndex = 0;
      diagram.dataset.pbMermaid = "true";
      diagram.dataset.pbMermaidTheme = document.documentElement.dataset.theme === "dark" ? "dark" : "light";
      const sourceRange = pre.getAttribute("data-pb-src");
      if (sourceRange !== null) diagram.setAttribute("data-pb-src", sourceRange);
      diagram.innerHTML = svg;
      diagram.setAttribute("role", "group");
      diagram.setAttribute("aria-label", diagram.querySelector("svg > title")?.textContent?.trim() || "Mermaid diagram");
      const previous = rendered.get(pre);
      pre.hidden = true;
      if (previous) previous.replaceWith(diagram);
      else pre.insertAdjacentElement("afterend", diagram);
      rendered.set(pre, diagram);
      failures.get(pre)?.remove();
      failures.delete(pre);
    } catch {
      if (isCurrent()) showFailure(pre, rendered, failures);
    } finally {
      scratch?.remove();
      if (scratch) scratches.delete(scratch);
    }
  })().catch(() => undefined);
}

/** Enhances canonical Mermaid fences and returns the lifecycle cleanup for the owning Prose effect. */
export function renderMermaidBlocks(container: HTMLElement): () => void {
  let cancelled = false;
  let generation = 0;
  let blocks: HTMLElement[] = [];
  const rendered = new Map<HTMLElement, HTMLElement>();
  const failures = new Map<HTMLElement, HTMLElement>();
  const scratches = new Set<HTMLElement>();
  const timers = new Map<HTMLElement, ReturnType<typeof setTimeout>>();
  let subscribed = false;
  let unsubscribe: (() => void) | undefined;

  function current(generationAtSchedule: number, pre: HTMLElement): boolean {
    return !cancelled && generation === generationAtSchedule && container.isConnected && container.contains(pre);
  }

  function clearTimers(): void {
    timers.forEach((timer) => clearTimeout(timer));
    timers.clear();
  }

  function clearAll(): void {
    blocks.forEach((pre) => clearBlock(pre, rendered, failures));
    rendered.clear();
    failures.clear();
    scratches.forEach((scratch) => scratch.remove());
    scratches.clear();
  }

  function rerender(): void {
    if (cancelled) return;
    generation += 1;
    blocks = findMermaidBlocks(container);
    if (blocks.length === 0) {
      unsubscribe?.();
      unsubscribe = undefined;
      subscribed = false;
      return;
    }
    if (!subscribed) {
      subscribed = true;
      unsubscribe = subscribeDisplayMode(rerender);
    }
    const generationAtSchedule = generation;
    // Only the first schedule hides source, so a rerender never hides source the reader can already see
    // (a failure, an oversized fence, or a render past the bound); every other block is already hidden.
    const firstSchedule = generationAtSchedule === 1;
    blocks.forEach((pre) => {
      if (firstSchedule && mermaidSource(pre).length <= MAX_SOURCE_LENGTH) pre.hidden = true;
      // A rerender keeps a pending block's running timer, so the reveal deadline never restarts.
      if (pre.hidden && !rendered.has(pre) && !timers.has(pre)) {
        timers.set(pre, setTimeout(() => {
          timers.delete(pre);
          if (!cancelled && container.contains(pre) && !rendered.has(pre)) pre.hidden = false;
        }, PENDING_SOURCE_HIDE_MS));
      }
      void enqueueRender(() =>
        renderBlock(pre, () => current(generationAtSchedule, pre), rendered, failures, scratches),
      );
    });
  }

  rerender();
  return () => {
    cancelled = true;
    generation += 1;
    clearTimers();
    unsubscribe?.();
    clearAll();
  };
}
