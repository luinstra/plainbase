import { useReducer, useSyncExternalStore } from "react";
import { getDisplayMode, getThemeChoice, setThemeChoice, subscribeDisplayMode, toggleDisplayMode } from "../theme";

/**
 * Display-mode controls share the owner's snapshot and system subscription.
 * With a theme catalog, a native select before the button holds the reader's theme choice; the store owns that value.
 */
export function ThemeToggle({ themes }: { themes?: readonly string[] }) {
  const mode = useSyncExternalStore(subscribeDisplayMode, getDisplayMode);
  const [, rerender] = useReducer((tick: number) => tick + 1, 0);
  const dark = mode === "dark";
  const choice = getThemeChoice();
  return (
    <>
      {themes?.length ? (
        <select
          data-pb-theme-menu
          aria-label="Theme"
          value={choice !== undefined && themes.includes(choice) ? choice : ""}
          onChange={(event) => {
            setThemeChoice(event.target.value || undefined);
            rerender();
          }}
          className="w-0 min-w-16 max-w-40 flex-1 max-md:hidden rounded border border-edge bg-surface px-2 py-1.5 text-sm text-muted hover:text-ink"
        >
          <option value="">Site theme</option>
          {themes.map((name) => <option key={name} value={name}>{themeLabel(name)}</option>)}
        </select>
      ) : null}
      <button
        type="button"
        data-pb-theme-toggle
        onClick={() => toggleDisplayMode()}
        aria-label={dark ? "Switch to light mode" : "Switch to dark mode"}
        title={dark ? "Switch to light mode" : "Switch to dark mode"}
        className="rounded border border-edge p-1.5 text-muted hover:bg-hovered hover:text-ink"
      >
        {dark ? <MoonIcon /> : <SunIcon />}
      </button>
    </>
  );
}

/** A theme name as the menu shows it: its hyphen-separated words, each capitalised. */
function themeLabel(name: string): string {
  if (name === "github") return "GitHub";
  return name.split("-").map((word) => word.charAt(0).toUpperCase() + word.slice(1)).join(" ");
}

function SunIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
      <circle cx="12" cy="12" r="4" />
      <path d="M12 2v2m0 16v2M4.9 4.9l1.4 1.4m11.4 11.4 1.4 1.4M2 12h2m16 0h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" />
    </svg>
  );
}

function MoonIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
      <path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8Z" />
    </svg>
  );
}
