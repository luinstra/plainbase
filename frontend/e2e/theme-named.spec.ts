import { readFileSync } from "node:fs";
import type { Page } from "@playwright/test";
import type { TreeResponse } from "../src/api/types";
import { declarations, parse, stripComments, type Color } from "../src/__tests__/contrastResolver";
import { assemble, builtinSlots, fixtureDefinitions, fourInputDefinition, selectors, tokenValue } from "../src/__tests__/themeCandidates";
import { gotoExpectStatus, selectSidebarRoot } from "./helpers";
import { expect, test } from "./smoke-fixtures";
import { normalizeColors } from "./theme-colors";

type Violation = { violatedDirective: string; blockedURI: string };

function distance(left: Color, right: Color): number {
  return Math.max(...left.map((value, index) => Math.abs(value - right[index])));
}

async function bodyDistance(page: Page, target: Color): Promise<number> {
  const value = await page.locator("body").evaluate((element) => getComputedStyle(element).backgroundColor);
  return distance((await normalizeColors(page, [value]))[0], target);
}

test.use({ smokeData: {
  files: { "paper-light.css": fourInputDefinition("opaque-light"), "paper-dark.css": fourInputDefinition("opaque-dark") },
  namedThemes: { paper: { light: "paper-light.css", dark: "paper-dark.css" } },
  rootThemes: { extra: "paper" },
} });

test("a cold deep link into a themed root ends on the root's pair", async ({ page, request }, testInfo) => {
  const tree = await (await request.get("/api/v1/tree")).json() as TreeResponse;
  expect(tree.themes, "catalog").toEqual(["paper", "plainbase", "catppuccin", "da-one", "github", "sepia", "slate"]);
  expect(tree.roots.find((entry) => entry.root === "extra")?.theme, "root assignment").toBe("paper");

  await page.addInitScript(() => {
    const sink: Violation[] = [];
    (window as unknown as { __cspViolations: Violation[] }).__cspViolations = sink;
    window.addEventListener("securitypolicyviolation", (event) => {
      sink.push({ violatedDirective: event.violatedDirective, blockedURI: event.blockedURI });
    });
  });
  await page.emulateMedia({ colorScheme: "light" });
  await gotoExpectStatus(page, "/extra/guides/deploy-guide");

  const expected = parse(fixtureDefinitions()["opaque-light"]["--pb-theme-background"]);
  const builtin = tokenValue(assemble("light", builtinSlots()), "--pb-surface") as Color;
  expect(distance(expected, builtin), "pair surface differs from the bundled one").toBeGreaterThanOrEqual(0.02);
  try {
    await expect.poll(() => bodyDistance(page, expected), { message: "body background reaches the pair's surface" })
      .toBeLessThanOrEqual(0.002);
  } finally {
    // Tells a pair that was never staged from one whose staged links never loaded.
    await testInfo.attach("stylesheet-links", { contentType: "text/plain", body: JSON.stringify(await page.evaluate(() =>
      [...document.querySelectorAll<HTMLLinkElement>('link[rel="stylesheet"]')].map((link) => [link.getAttribute("href"), link.media])), null, 2) });
  }
  expect(await page.evaluate(() => (window as unknown as { __cspViolations: Violation[] }).__cspViolations), "CSP violations").toEqual([]);
});

test.describe("a root assigned a shipped pair", () => {
  test.use({ smokeData: { rootThemes: { extra: "sepia" } } });

  test("a cold deep link into the root ends on the shipped pair", async ({ page, request }, testInfo) => {
    const tree = await (await request.get("/api/v1/tree")).json() as TreeResponse;
    expect(tree.themes, "catalog").toEqual(["plainbase", "catppuccin", "da-one", "github", "sepia", "slate"]);
    expect(tree.roots.find((entry) => entry.root === "extra")?.theme, "root assignment").toBe("sepia");

    await page.addInitScript(() => {
      const sink: Violation[] = [];
      (window as unknown as { __cspViolations: Violation[] }).__cspViolations = sink;
      window.addEventListener("securitypolicyviolation", (event) => {
        sink.push({ violatedDirective: event.violatedDirective, blockedURI: event.blockedURI });
      });
    });
    await page.emulateMedia({ colorScheme: "light" });
    await gotoExpectStatus(page, "/extra/guides/deploy-guide");

    const expected = parse(declarations(stripComments(readFileSync(
      "../server/crates/plainbase-domain/src/theming/shipped/sepia-light.css", "utf8")))["--pb-theme-background"]);
    const builtin = tokenValue(assemble("light", builtinSlots()), "--pb-surface") as Color;
    expect(distance(expected, builtin), "pair surface differs from the bundled one").toBeGreaterThanOrEqual(0.02);
    try {
      await expect.poll(() => bodyDistance(page, expected), { message: "body background reaches the pair's surface" })
        .toBeLessThanOrEqual(0.002);
    } finally {
      await testInfo.attach("stylesheet-links", { contentType: "text/plain", body: JSON.stringify(await page.evaluate(() =>
        [...document.querySelectorAll<HTMLLinkElement>('link[rel="stylesheet"]')].map((link) => [link.getAttribute("href"), link.media])), null, 2) });
    }
    expect(await page.evaluate(() => (window as unknown as { __cspViolations: Violation[] }).__cspViolations), "CSP violations").toEqual([]);
  });
});

test("moving in the app from a themed root to an unthemed one returns to the bundled pair", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "light" });
  await gotoExpectStatus(page, "/extra/guides/deploy-guide");
  const paper = parse(fixtureDefinitions()["opaque-light"]["--pb-theme-background"]);
  const builtin = tokenValue(assemble("light", builtinSlots()), "--pb-surface") as Color;
  await expect.poll(() => bodyDistance(page, paper), { message: "body background reaches the pair's surface" })
    .toBeLessThanOrEqual(0.002);

  await selectSidebarRoot(page, "docs");
  await expect(page).toHaveURL("/docs");
  await expect.poll(() => bodyDistance(page, builtin), { message: "body background returns to the bundled surface" })
    .toBeLessThanOrEqual(0.002);
  expect(await page.evaluate(() => [...document.querySelectorAll<HTMLLinkElement>('link[rel="stylesheet"][href^="/_plainbase/theme-"]')]
    .map((link) => [link.getAttribute("href"), link.media]))).toEqual([["/_plainbase/theme-light.css", ""], ["/_plainbase/theme-dark.css", ""]]);
});

test.describe("a reader's theme choice", () => {
  test.use({ smokeData: {
    files: {
      "paper-light.css": fourInputDefinition("opaque-light"),
      "paper-dark.css": fourInputDefinition("opaque-dark"),
      // Dark colours under the light selector, so the chosen pair differs from both the root's pair and the bundled one.
      "ink-light.css": fourInputDefinition("opaque-dark").replace(selectors.dark, selectors.light),
    },
    namedThemes: { paper: { light: "paper-light.css", dark: "paper-dark.css" }, ink: { light: "ink-light.css" } },
    rootThemes: { extra: "paper" },
  } });

  const paper = parse(fixtureDefinitions()["opaque-light"]["--pb-theme-background"]);
  const ink = parse(fixtureDefinitions()["opaque-dark"]["--pb-theme-background"]);

  test("a choice survives a reload and wins over the root's theme", async ({ page }) => {
    await page.emulateMedia({ colorScheme: "light" });
    await gotoExpectStatus(page, "/extra/guides/deploy-guide");
    const menu = page.locator("[data-pb-theme-menu]");
    await menu.selectOption("ink");
    await expect.poll(() => bodyDistance(page, ink), { message: "body background reaches the chosen pair's surface" })
      .toBeLessThanOrEqual(0.002);

    await page.reload();
    await expect(menu).toHaveValue("ink");
    await expect.poll(() => bodyDistance(page, ink), { message: "the chosen pair still applies after a reload" })
      .toBeLessThanOrEqual(0.002);
  });

  test("clearing the choice returns to the root's theme", async ({ page }) => {
    await page.emulateMedia({ colorScheme: "light" });
    await gotoExpectStatus(page, "/extra/guides/deploy-guide");
    const menu = page.locator("[data-pb-theme-menu]");
    await menu.selectOption("ink");
    await expect.poll(() => bodyDistance(page, ink), { message: "body background reaches the chosen pair's surface" })
      .toBeLessThanOrEqual(0.002);

    await menu.selectOption({ label: "Site theme" });
    await expect.poll(() => bodyDistance(page, paper), { message: "body background returns to the root's pair" })
      .toBeLessThanOrEqual(0.002);
  });
});
