# Unreleased

## Added

- **The macOS desktop app is a release download.** Releases now attach
  `plainbase-desktop-macos-arm64.zip`, the desktop app for Apple Silicon and macOS 14 or later,
  bundled with that release's server. The app has an ad hoc signature and is not notarized, so macOS
  blocks the first launch of a downloaded copy: allow it under System Settings > Privacy & Security,
  or run `xattr -dr com.apple.quarantine /Applications/Plainbase.app`. See the getting started guide
  (`docs/getting-started.md`).
- **Custom CSS can target one root.** The page's `<html>` element now carries `data-pb-root` with
  the current root's name, so `custom.css` can scope rules with a selector such as
  `:root[data-pb-root="handbook"]`. See the theming guide (`docs/theming.md`).
- **A root can have its own theme.** Declare named theme pairs under `[theme.named.<name>]` in
  `plainbase.toml`, or use one of the shipped pairs below, and assign one to a root under
  `[theme.roots]`. `[theme]` still selects files only, so it cannot select a shipped pair. Pages in
  that root switch to the pair once both of its stylesheets have loaded, so on a cold load they can
  first appear with the `[theme]` selection. See the theming guide (`docs/theming.md`).
- **Readers can choose a theme.** Every install, including the desktop app, now has a theme menu in
  the header on screens 768px and wider. It lists "Site theme", any declared pairs and six pairs
  that ship with Plainbase: `plainbase`, Plainbase's own bundled look, which a reader can pick even
  where `[theme]` or a root selects another; `catppuccin`, `da-one` and `github`, adapted from
  Tinted Theming schemes; and `sepia` and `slate`. The menu shows each name with words capitalised,
  such as "Da One" and "GitHub". `custom.css` still applies over a shipped pair, so an input it
  overrides also changes them. The choice applies on every page, ahead of a root's theme and the
  `[theme]` selection, and the browser keeps it across reloads; "Site theme" clears it. On a cold
  load or reload the page can first appear with the `[theme]` selection. To hide the menu, add
  `[data-pb-theme-menu] { display: none; }` to `custom.css`. That hides the control only: the
  shipped pairs are still served, and a reader who already chose a pair keeps it. See the theming
  guide (`docs/theming.md`).

## Changed

- **Custom CSS has a list of public hooks.** The theming guide (`docs/theming.md`) now lists the
  `.pb-*` classes and `data-pb-*` attributes that custom CSS can rely on. No hook was renamed or
  removed. Unlisted hooks are internal and may change in a later release, except `data-pb-src` and
  `data-pb-link-*` in rendered page HTML, which belong to the HTTP API; move rules that target other
  unlisted hooks to a listed hook.

## Fixed

- On a public install, a page address with `?mode=history` now shows the page and requests no
  history, instead of a history view that cannot load.
