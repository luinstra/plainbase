import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test } from "./smoke-fixtures";
import { gotoAndWaitForSearchReady, gotoExpectStatus, waitForSearchReady } from "./helpers";

for (const theme of ["light", "dark"] as const) {
  test(`${theme} shell stays centered and long sidebar titles stay whole and scroll into view at desktop widths`, async ({ page, smokeServer }, testInfo) => {
    await page.emulateMedia({ colorScheme: theme });
    const folder = "release-notes";
    const deepFolder = `${folder}/platform-integrations/enterprise-deployment-guides/operational-rollout-procedures-and-troubleshooting`;
    const title = "Release notes for the documentation platform and all of its integrations";
    for (const fixtureFolder of [folder, deepFolder]) {
      mkdirSync(path.join(smokeServer.contentDir, fixtureFolder), { recursive: true });
      writeFileSync(path.join(smokeServer.contentDir, fixtureFolder, "overview.md"), `---\ntitle: ${title}\n---\n# Release notes\n\nThe latest improvements to our documentation.\n`);
      await expect.poll(async () => (await page.request.get(`/api/v1/pages/by-path/docs/${fixtureFolder}/overview`)).status()).toBe(200);
    }

    const expectSidebarTitleReadable = async () => {
      const current = page.locator('.pb-sidebar a[aria-current="page"]');
      await expect(current).toHaveText(title);
      await expect(current.locator("svg")).toHaveAttribute("aria-hidden", "true");
      const label = current.locator("span");
      await expect(label).toHaveAttribute("title", title);
      expect.soft(await label.evaluate((el) => el.scrollWidth <= el.clientWidth && getComputedStyle(el).textOverflow !== "ellipsis")).toBe(true);
      expect(await current.evaluate((el) => getComputedStyle(el).fontWeight)).toBe("600");
      expect(await page.locator("[data-pb-sidebar]").evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true);
      const reach = await label.evaluate((el) => {
        const aside = el.closest<HTMLElement>("[data-pb-sidebar]")!;
        aside.scrollLeft = aside.scrollWidth;
        const left = aside.getBoundingClientRect().left + aside.clientLeft;
        const result = { label: el.getBoundingClientRect().right, left, right: left + aside.clientWidth };
        aside.scrollLeft = 0;
        return result;
      });
      expect(reach.label).toBeGreaterThan(reach.left);
      expect(reach.label).toBeLessThanOrEqual(reach.right);
    };

    for (const width of [1280, 1440]) {
      await page.setViewportSize({ width, height: 1000 });
      await gotoAndWaitForSearchReady(page, `/docs/${folder}/overview`);
      const geometry = await page.locator("[data-pb-header]").evaluate((header) => {
        const rect = (selector: string) => header.querySelector(selector)!.getBoundingClientRect().toJSON();
        return { header: header.getBoundingClientRect().toJSON(), search: rect("[data-pb-search-trigger]"),
          logo: rect("[data-pb-home]"), actions: rect(".pb-header-actions") };
      });
      expect(geometry.header.height).toBe(56);
      expect(geometry.search.width).toBe(480);
      // Center in the usable header width, excluding the browser's reserved scrollbar gutter.
      expect(Math.abs(geometry.search.x + geometry.search.width / 2 - (geometry.header.x + geometry.header.width / 2))).toBeLessThanOrEqual(1);
      expect(geometry.logo.right).toBeLessThan(geometry.search.x);
      expect(geometry.search.right).toBeLessThan(geometry.actions.x);
      await expectSidebarTitleReadable();
      const sidebar = page.locator("[data-pb-sidebar]");
      await expect(sidebar.getByRole("link", { name: "Release notes", exact: true })).toHaveAttribute("href", "/docs/release-notes");
      await expect(page.locator("[data-pb-root-selector]")).toHaveCount(0);
      await page.screenshot({ path: testInfo.outputPath(`${theme}-shell-${width}.png`), fullPage: true });

      await gotoAndWaitForSearchReady(page, `/docs/${deepFolder}/overview`);
      await expectSidebarTitleReadable();
      await expect(sidebar.locator('[data-pb-folder-toggle][aria-expanded="true"]')).toHaveCount(4);
      const deepLabel = sidebar.locator(`a[href="/docs/${deepFolder}"] span`);
      await expect(deepLabel).toHaveAttribute("title", "Operational rollout procedures and troubleshooting");
      expect.soft(await deepLabel.evaluate((el) => el.scrollWidth <= el.clientWidth && getComputedStyle(el).textOverflow !== "ellipsis")).toBe(true);
      await page.screenshot({ path: testInfo.outputPath(`${theme}-deep-shell-${width}.png`), fullPage: true });
    }

    await gotoAndWaitForSearchReady(page, `/docs/${folder}/overview`);
    await page.locator("[data-pb-search-trigger]").click();
    await expect(page.locator("[data-pb-search-input]")).toBeFocused();
    await page.keyboard.press("Escape");
    await page.keyboard.press("ControlOrMeta+k");
    await expect(page.locator("[data-pb-search-input]")).toBeFocused();
    await page.keyboard.press("Escape");
    await page.locator("[data-pb-edit-page]").click();
    await expect(page.locator("[data-pb-editor] [data-pb-view-page]")).toBeVisible();
    await expect(page.locator("[data-pb-header] [data-pb-view-page]")).toHaveCount(0);
    await expect(page.locator("[data-pb-header] [data-pb-edit-page]")).toHaveCount(0);
    await page.screenshot({ path: testInfo.outputPath(`${theme}-editor-header.png`), fullPage: true });
    await gotoExpectStatus(page, "/docs/release-notes");
    expect(await page.locator('.pb-sidebar a[aria-current="page"]').evaluate((el) => getComputedStyle(el).fontWeight)).toBe("700");
    const currentFolder = page.locator('.pb-sidebar a[aria-current="page"]').locator("..");
    const toggle = currentFolder.locator("[data-pb-folder-toggle]");
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    const refinementScreenshots = path.resolve("../.crew/ui-designer-round-two-screenshots");
    mkdirSync(refinementScreenshots, { recursive: true });
    await page.screenshot({ path: path.join(refinementScreenshots, `${theme}-current-folder.png`), fullPage: false });
    await toggle.click();
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await page.evaluate(() => history.pushState(null, "", `${location.pathname}?context=folder#same-folder`));
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
  });
}

test("the sidebar handle resizes from the width on screen and keeps it after a reload", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 1000 });
  await gotoAndWaitForSearchReady(page, "/docs/welcome");
  await page.setViewportSize({ width: 1600, height: 1000 });
  const aside = page.locator("[data-pb-sidebar]");
  const handle = page.getByRole("separator", { name: "Resize sidebar" });
  const asideWidth = () => aside.evaluate((el) => el.getBoundingClientRect().width);
  const expectAsideWidth = (target: number) =>
    expect.poll(async () => Math.abs((await asideWidth()) - target), { message: `sidebar width near ${target}` }).toBeLessThanOrEqual(1);
  const drag = async (toX: number) => {
    const box = (await handle.boundingBox())!;
    const y = box.y + box.height / 2;
    await page.mouse.move(box.x + box.width / 2, y);
    await page.mouse.down();
    await page.mouse.move(toX, y, { steps: 5 });
    await page.mouse.up();
  };

  // The CSS default follows the window, so the first key press must start from the grown width.
  await expect.poll(asideWidth).toBeGreaterThan(256);
  const w0 = Math.round(await asideWidth());
  await expect(handle).toHaveAttribute("aria-valuenow", String(w0));
  await handle.focus();
  await page.keyboard.press("ArrowRight");
  await expectAsideWidth(w0 + 16);
  await expect(handle).toHaveAttribute("aria-valuenow", String(w0 + 16));

  const before = (await handle.boundingBox())!;
  await drag(before.x + before.width / 2 + 100);
  await expectAsideWidth(w0 + 116);
  const edges = await page.evaluate(() => ({
    aside: document.querySelector("[data-pb-sidebar]")!.getBoundingClientRect().right,
    main: document.querySelector("[data-pb-main]")!.getBoundingClientRect().left,
  }));
  expect(Math.abs(edges.main - edges.aside)).toBeLessThanOrEqual(1);

  await page.reload();
  await waitForSearchReady(page);
  await expectAsideWidth(w0 + 116);
  await handle.focus();
  await page.keyboard.press("ArrowLeft");
  await expectAsideWidth(w0 + 100);

  await drag(1);
  await expectAsideWidth(224);
  await drag(1599);
  await expectAsideWidth(480);
});
