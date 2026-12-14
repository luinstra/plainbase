import { expect, test } from "./smoke-fixtures";
import { gotoExpectStatus, headerGeometry } from "./helpers";

test("the header search stays capped and centered and never crushes the logo or actions", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await gotoExpectStatus(page, "/docs/welcome");
  await expect(page.locator("[data-pb-header] [data-pb-edit-page]")).toBeVisible();
  const logoWidth = (await headerGeometry(page)).logo.width;

  for (const width of [1440, 1280, 1279, 1200, 1000, 900, 375]) {
    await page.setViewportSize({ width, height: 900 });
    const { header, paddingRight, search, searchTrack, logo, actions } = await headerGeometry(page);
    expect(Math.abs(logo.width - logoWidth), `logo width at ${width}`).toBeLessThanOrEqual(0.5);
    if (width >= 1200) {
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
});
