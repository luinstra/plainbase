import { expect, test, type Page } from "./smoke-fixtures";
import { gotoExpectStatus, headerGeometry } from "./helpers";

/** Signed-in header at narrow widths: the search stays capped and the logo and actions stay whole. */
async function expectNarrowHeader(page: Page, required: string[], widths: number[]) {
  for (const selector of required) await expect(page.locator(`[data-pb-header] ${selector}`)).toHaveCount(1);
  const logoWidth = (await headerGeometry(page)).logo.width;
  for (const width of widths) {
    await page.setViewportSize({ width, height: 720 });
    const { header, paddingRight, search, searchTrack, logo, actions } = await headerGeometry(page);
    for (const selector of required) await expect(page.locator(`[data-pb-header] ${selector}`)).toBeVisible();
    expect(Math.abs(logo.width - logoWidth), `logo width at ${width}`).toBeLessThanOrEqual(0.5);
    expect(search.left, `search inside its track at ${width}`).toBeGreaterThanOrEqual(searchTrack.left - 0.5);
    expect(search.right, `search inside its track at ${width}`).toBeLessThanOrEqual(searchTrack.right + 0.5);
    expect(search.width, `search width at ${width}`).toBeLessThanOrEqual(480);
    expect(logo.right, `logo before search at ${width}`).toBeLessThanOrEqual(search.left);
    expect(search.right, `search before actions at ${width}`).toBeLessThanOrEqual(actions.left);
    expect(actions.right, `actions whole at ${width}`).toBeLessThanOrEqual(header.right - paddingRight + 0.5);
  }
  await page.setViewportSize({ width: 1280, height: 720 });
}

/**
 * P4 review-queue E2E against a fresh REAL server in ENFORCED builtin mode.
 *
 * One end-to-end flow (the bootstrap token is single-use, so the whole flow shares one login):
 *  1. consume the bootstrap → the first ADMIN, logged into the browser context.
 *  2. as the agent (Bearer pb_…) propose an EDIT.
 *  3. as the reviewer (browser) open /review, see the diff, Approve → the proposal applies (APPLIED).
 *  4. drift a second proposal's page out-of-band → its detail shows the banner and approve is disabled.
 */

test("agent proposes → reviewer approves → applied; a drifted proposal blocks approval", async ({ page, request, smokeServer }) => {
  const seed = smokeServer.seed;
  if (!seed) throw new Error("auth smoke server did not provide credentials");
  const { setupToken, agentToken } = seed;
  const agentAuth = { Authorization: `Bearer ${agentToken}` };
  const stamp = Date.now();

  // 1. Create the first admin (single-use bootstrap) — page.request shares the browser context's cookies, so
  // the browser is now logged in. The 201 carries the CSRF token for our out-of-band admin PUT below.
  const consume = await page.request.post("/api/v1/setup/consume", {
    data: { token: setupToken, username: "smoke-admin", password: "smoke-pass-1234" },
  });
  expect(consume.status()).toBe(201);
  const { csrf_token: csrf } = (await consume.json()) as { csrf_token: string };

  // 2. As the agent: read a fixture page, then propose an edit against its current hash.
  const readA = await request.get("/api/v1/pages/by-path/docs/guides/deploy-guide", { headers: agentAuth });
  expect(readA.ok()).toBe(true);
  const pageA = (await readA.json()) as { id: string; content_hash: string; markdown: string };
  const markerA = `proposed-by-agent-${stamp}`;
  const proposeA = await request.post("/api/v1/changes", {
    headers: { ...agentAuth, "content-type": "application/json" },
    data: { operation: "edit", page_id: pageA.id, base_hash: pageA.content_hash, proposed_content: `${pageA.markdown}\n\n${markerA}\n`, rationale: "e2e: tighten the guide" },
  });
  expect(proposeA.status()).toBe(201);
  const changeA = ((await proposeA.json()) as { id: string }).id;

  // 3. As the reviewer (browser): the queue lists the pending change; open it, see the diff, approve.
  await gotoExpectStatus(page, "/review");
  await expect(page.locator("[data-pb-sidebar] [data-pb-review-nav]")).toBeVisible(); // the session-gated workspace link
  await expect(page.locator(`[data-pb-review-row]`).first()).toBeVisible();
  await expectNarrowHeader(page, ["[data-pb-review-nav]"], [900, 375]);
  // Edit and Review together are the widest signed-in header. At 375 the logo and these actions leave
  // the search less than its minimum width, which is the deferred phone layout, so 375 is not checked.
  await gotoExpectStatus(page, "/docs/guides/deploy-guide");
  await expectNarrowHeader(page, ["[data-pb-edit-page]", "[data-pb-review-nav]"], [900]);

  await gotoExpectStatus(page, `/review/${changeA}`);
  await expect(page.locator("[data-pb-diff]")).toBeVisible();
  await expect(page.locator("[data-pb-review-rationale]")).toContainText("tighten the guide");
  const approve = page.locator("[data-pb-review-approve]");
  await expect(approve).toBeEnabled();
  await approve.click();
  // The apply lands: the detail refetches to the APPLIED state.
  await expect(page.locator('[data-pb-review-status="APPLIED"]')).toBeVisible();

  // 4. Drift scenario: propose against a SECOND page, then mutate that page out-of-band so the PENDING
  // proposal's base goes stale → the detail must show the banner and disable approval.
  const readB = await request.get("/api/v1/pages/by-path/docs/guides/editor", { headers: agentAuth });
  expect(readB.ok()).toBe(true);
  const pageB = (await readB.json()) as { id: string; content_hash: string; markdown: string };
  const proposeB = await request.post("/api/v1/changes", {
    headers: { ...agentAuth, "content-type": "application/json" },
    data: { operation: "edit", page_id: pageB.id, base_hash: pageB.content_hash, proposed_content: `${pageB.markdown}\n\nproposal-b-${stamp}\n`, rationale: "e2e: edit the editor doc" },
  });
  expect(proposeB.status()).toBe(201);
  const changeB = ((await proposeB.json()) as { id: string }).id;

  // Out-of-band admin edit (cookie + CSRF) drifts page B from under the proposal.
  const drift = await page.request.put(`/api/v1/pages/${pageB.id}`, {
    headers: { "content-type": "text/markdown", "if-match": `"${pageB.content_hash}"`, "X-CSRF-Token": csrf },
    data: `${pageB.markdown}\n\ndrifted-out-of-band-${stamp}\n`,
  });
  expect(drift.ok()).toBe(true);

  await gotoExpectStatus(page, `/review/${changeB}`);
  await expect(page.locator("[data-pb-review-drift-banner]")).toBeVisible();
  await expect(page.locator("[data-pb-review-approve]")).toBeDisabled();
});
