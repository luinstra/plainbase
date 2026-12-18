import type { Page } from "@playwright/test";
import { fourInputDefinition } from "../src/__tests__/themeCandidates";
import { expect, test } from "./smoke-fixtures";
import { gotoExpectStatus, headerGeometry } from "./helpers";

/** The search is exactly 480 and centred from `centredFrom` up; narrower, it may drift and shrink but never crushes its neighbours. */
async function expectSearchGeometry(page: Page, centredFrom: number, atWidth?: (width: number) => Promise<void>) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await gotoExpectStatus(page, "/docs/welcome");
  await expect(page.locator("[data-pb-header] [data-pb-edit-page]")).toBeVisible();
  const logoWidth = (await headerGeometry(page)).logo.width;

  for (const width of [1440, 1280, 1279, 1200, 1000, 900, 375]) {
    await page.setViewportSize({ width, height: 900 });
    await atWidth?.(width);
    const { header, paddingRight, search, searchTrack, logo, actions } = await headerGeometry(page);
    expect(Math.abs(logo.width - logoWidth), `logo width at ${width}`).toBeLessThanOrEqual(0.5);
    if (width >= centredFrom) {
      expect(search.width, `search width at ${width}`).toBe(480);
      const offset = search.left + search.width / 2 - (header.left + header.width / 2);
      expect(Math.abs(offset), `search centre at ${width}`).toBeLessThanOrEqual(1);
      expect(logo.right, `logo before search at ${width}`).toBeLessThan(search.left);
      expect(search.right, `search before actions at ${width}`).toBeLessThan(actions.left);
    } else {
      // A narrow header lets the search drift off centre and then shrink, so centring and the exact
      // width are not checked here.
      expect(search.left, `search inside its track at ${width}`).toBeGreaterThanOrEqual(searchTrack.left - 0.5);
      expect(search.right, `search inside its track at ${width}`).toBeLessThanOrEqual(searchTrack.right + 0.5);
      expect(search.width, `search width at ${width}`).toBeLessThanOrEqual(480);
      expect(logo.right, `logo before search at ${width}`).toBeLessThanOrEqual(search.left);
      expect(search.right, `search before actions at ${width}`).toBeLessThanOrEqual(actions.left);
      expect(actions.right, `actions whole at ${width}`).toBeLessThanOrEqual(header.right - paddingRight + 0.5);
    }
  }
}

test("the header search stays capped and centered and never crushes the logo or actions", async ({ page }) => {
  // Every install has the theme menu, which leaves a 1200 header almost no slack, so centring is pinned from 1280 up.
  await expectSearchGeometry(page, 1280);
});

test.describe("with a theme menu", () => {
  test.use({ smokeData: {
    files: { "paper-light.css": fourInputDefinition("opaque-light") },
    namedThemes: { ["w".repeat(32)]: { light: "paper-light.css" } },
  } });

  test("a maximum-length theme name gives way before the search moves", async ({ page }) => {
    const menu = page.locator("[data-pb-theme-menu]");
    // At its 64px floor the menu leaves a 1200 header no room to spare, so centring is pinned from 1280 up.
    await expectSearchGeometry(page, 1280, async (width) => {
      if (width >= 900) {
        await expect(menu, `menu at ${width}`).toBeVisible();
        expect((await menu.boundingBox())!.width, `menu width at ${width}`).toBeGreaterThanOrEqual(64);
      } else {
        await expect(menu, `menu at ${width}`).toBeHidden();
      }
    });
    // Below 768px a signed-in header has no room for the menu beside the search hint.
    await page.setViewportSize({ width: 767, height: 900 });
    await expect(menu, "menu at 767").toBeHidden();
    await page.setViewportSize({ width: 768, height: 900 });
    await expect(menu, "menu at 768").toBeVisible();
  });
});
