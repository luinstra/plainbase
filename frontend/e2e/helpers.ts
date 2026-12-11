import { expect, type Locator, type Page, type Response } from "@playwright/test";

/**
 * Shared spec helpers. `playwright.config.ts` sets `testDir: "./e2e"` with the default `testMatch`
 * (`*.spec.ts`), so this module is never collected as a test file.
 *
 * `frontend/tsconfig.json` includes `e2e`, so `mise run frontend` typechecks these helpers.
 */

/** Opens a server-backed route and verifies the transport status before making DOM assertions. */
export async function gotoExpectStatus(page: Page, url: string, status = 200): Promise<Response | null> {
  const response = await page.goto(url);
  expect(response?.status(), url).toBe(status);
  return response;
}

/** Waits for the loaded tree UI gate before keyboard search; the always-mounted trigger is not a data signal. */
export async function waitForSearchReady(page: Page): Promise<void> {
  await expect(page.locator('[data-pb-sidebar] a[href="/docs"]')).toBeVisible();
  await expect(page.locator("[data-pb-search-trigger]")).toBeVisible();
}

/** Navigates with a status check, then waits until keyboard search can safely receive input. */
export async function gotoAndWaitForSearchReady(page: Page, url: string, status = 200): Promise<Response | null> {
  const response = await gotoExpectStatus(page, url, status);
  await waitForSearchReady(page);
  return response;
}

/** Plants a marker that a full page (re)load would wipe. */
export async function plantNoReloadMarker(page: Page) {
  await page.evaluate(() => {
    (window as unknown as Record<string, unknown>).__pbNoReload = true;
  });
}

export async function expectNoReload(page: Page) {
  expect(await page.evaluate(() => (window as unknown as Record<string, unknown>).__pbNoReload)).toBe(true);
}

/** The inverse: the marker is gone, so the browser built a NEW document rather than the router swapping views. */
export async function expectReloaded(page: Page) {
  expect(await page.evaluate(() => (window as unknown as Record<string, unknown>).__pbNoReload)).toBeUndefined();
}

/** Expands every currently reachable sidebar branch, including nested branches revealed along the way. */
export async function expandAllSidebarFolders(scope: Locator): Promise<void> {
  await expect(scope).toBeVisible();
  // The Shell renders a visible empty aside while its independent tree query is still loading.
  // Wait for the navigation itself; otherwise a fast page response can make this helper return too early.
  await expect(scope.getByRole("navigation", { name: "Documentation tree" })).toBeVisible();
  for (let expanded = 0; expanded < 100; expanded += 1) {
    const collapsed = scope.locator('[data-pb-folder-toggle][aria-expanded="false"]');
    if ((await collapsed.count()) === 0) return;
    // The tree re-sorts and inserts nested rows after each expansion. Pin the button by its unique
    // aria-controls id and wait for that exact row's state transition before resolving the next one;
    // repeatedly using the live `collapsed.first()` locator can otherwise click a moving target.
    const childrenId = await collapsed.first().getAttribute("aria-controls");
    if (!childrenId) throw new Error("expandable sidebar folder has no aria-controls target");
    const toggle = scope.locator(`[data-pb-folder-toggle][aria-controls="${childrenId}"]`);
    await toggle.click();
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
  }
  throw new Error("sidebar expansion exceeded 100 folders");
}

type Box = { left: number; right: number; width: number };

/**
 * Header layout boxes. The actions box is the union of the visible elements inside
 * `.pb-header-actions`: the actions element itself stretches to its grid track, and a Range misses
 * the buttons inside the `display: contents` page-actions wrapper. `searchTrack` is the middle grid
 * column, from the resolved track sizes.
 */
export async function headerGeometry(
  page: Page,
): Promise<{ header: Box; paddingRight: number; search: Box; searchTrack: Box; logo: Box; actions: Box }> {
  return page.locator("[data-pb-header]").evaluate((header) => {
    const box = ({ left, right, width }: DOMRect) => ({ left, right, width });
    const parts = [...header.querySelectorAll(".pb-header-actions *")]
      .map((element) => element.getBoundingClientRect())
      .filter((rect) => rect.width > 0 && rect.height > 0);
    const left = Math.min(...parts.map((rect) => rect.left));
    const right = Math.max(...parts.map((rect) => rect.right));
    const style = getComputedStyle(header);
    const headerBox = header.getBoundingClientRect();
    const [logoTrack, searchTrack] = style.gridTemplateColumns.split(" ").map(Number.parseFloat);
    const trackLeft =
      headerBox.left + header.clientLeft + Number.parseFloat(style.paddingLeft) + logoTrack + Number.parseFloat(style.columnGap);
    return {
      header: box(headerBox),
      paddingRight: Number.parseFloat(style.paddingRight),
      search: box(header.querySelector("[data-pb-search-trigger]")!.getBoundingClientRect()),
      searchTrack: { left: trackLeft, right: trackLeft + searchTrack, width: searchTrack },
      logo: box(header.querySelector("[data-pb-home]")!.getBoundingClientRect()),
      actions: { left, right, width: right - left },
    };
  });
}

/** Opens the themed root listbox and activates one configured root. */
export async function selectSidebarRoot(page: Page, root: string): Promise<void> {
  const trigger = page.locator("[data-pb-root-selector]");
  await trigger.click();
  const option = page.locator(`[data-pb-root-option="${root}"]`);
  await expect(option).toHaveCount(1);
  await option.click();
}
