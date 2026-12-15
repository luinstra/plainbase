# Unreleased

## Added

- **Custom CSS can target one root.** The page's `<html>` element now carries `data-pb-root` with
  the current root's name, so `custom.css` can scope rules with a selector such as
  `:root[data-pb-root="handbook"]`. See the theming guide (`docs/theming.md`).
- **A root can have its own theme.** Declare named theme pairs under `[theme.named.<name>]` in
  `plainbase.toml` and assign one to a root under `[theme.roots]`. Pages in that root switch to the
  pair once both of its stylesheets have loaded, so on a cold load they can first appear with the
  `[theme]` selection. See the theming guide (`docs/theming.md`).
- **Readers can choose a theme.** When named theme pairs are configured, a theme menu in the
  header lets a reader pick one. The choice applies on every page, ahead of a root's theme and the
  `[theme]` selection, and the browser keeps it across reloads; "Site theme" clears it. On a cold
  load or reload the page can first appear with the `[theme]` selection. See the theming guide
  (`docs/theming.md`).

## Changed

- **Custom CSS has a list of public hooks.** The theming guide (`docs/theming.md`) now lists the
  `.pb-*` classes and `data-pb-*` attributes that custom CSS can rely on. No hook was renamed or
  removed. Unlisted hooks are internal and may change in a later release, except `data-pb-src` and
  `data-pb-link-*` in rendered page HTML, which belong to the HTTP API; move rules that target other
  unlisted hooks to a listed hook.

## Fixed

- On a public install, a page address with `?mode=history` now shows the page and requests no
  history, instead of a history view that cannot load.
