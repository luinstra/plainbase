import { readFileSync } from "node:fs";
import type { Page } from "@playwright/test";
import { declarations, parse, stripComments, type Color } from "../src/__tests__/contrastResolver";
import { assemble, builtinSlots, tokenValue } from "../src/__tests__/themeCandidates";
import { gotoExpectStatus } from "./helpers";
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

test.use({ viewport: { width: 1280, height: 720 } });

test("a default install offers the shipped pairs, and a choice applies and survives a reload", async ({ page }) => {
  const sepia = parse(declarations(stripComments(readFileSync(
    "../server/crates/plainbase-domain/src/theming/shipped/sepia-light.css", "utf8")))["--pb-theme-background"]);
  const builtin = tokenValue(assemble("light", builtinSlots()), "--pb-surface") as Color;
  expect(distance(sepia, builtin), "sepia surface differs from the bundled one").toBeGreaterThanOrEqual(0.02);

  await page.addInitScript(() => {
    const sink: Violation[] = [];
    (window as unknown as { __cspViolations: Violation[] }).__cspViolations = sink;
    window.addEventListener("securitypolicyviolation", (event) => {
      sink.push({ violatedDirective: event.violatedDirective, blockedURI: event.blockedURI });
    });
  });
  await page.emulateMedia({ colorScheme: "light" });
  await gotoExpectStatus(page, "/docs/welcome");
  const menu = page.locator("[data-pb-theme-menu]");
  await expect(menu.locator("option")).toHaveText(["Site theme", "Plainbase", "Catppuccin", "Da One", "GitHub", "Sepia", "Slate"]);

  const violations = () => page.evaluate(() => (window as unknown as { __cspViolations: Violation[] }).__cspViolations);
  await menu.selectOption("sepia");
  await expect.poll(() => bodyDistance(page, sepia), { message: "body background reaches the sepia surface" })
    .toBeLessThanOrEqual(0.002);
  expect(await violations(), "CSP violations before the reload").toEqual([]);
  await page.reload();
  await expect(menu).toHaveValue("sepia");
  await expect.poll(() => bodyDistance(page, sepia), { message: "sepia still applies after a reload" })
    .toBeLessThanOrEqual(0.002);
  expect(await violations(), "CSP violations after the reload").toEqual([]);
});

test.describe("with the menu hidden by custom.css", () => {
  test.use({ smokeData: { files: { "custom.css": "[data-pb-theme-menu] { display: none; }" } } });

  test("the rule hides the menu", async ({ page }) => {
    await gotoExpectStatus(page, "/docs/welcome");
    const menu = page.locator("[data-pb-theme-menu]");
    // Hidden passes before the menu mounts, so first wait for it to exist.
    await expect(menu).toHaveCount(1);
    await expect(menu).toBeHidden();
  });
});
