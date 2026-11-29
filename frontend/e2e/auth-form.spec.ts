import { expect, test } from "./smoke-fixtures";
import { gotoExpectStatus, plantNoReloadMarker, expectNoReload } from "./helpers";
import { createServer } from "node:http";

// Every case handles disposable credentials, so all three disable automatic captures.
const credentialTest = test.extend({ trace: "off", screenshot: "off", video: "off" });
credentialTest.describe("account setup", () => {

  credentialTest("explicit setup creates an account without reloading, then chosen credentials sign in again", async ({ page, smokeServer, trace, screenshot, video }) => {
    expect({ trace, screenshot, video }).toEqual({ trace: "off", screenshot: "off", video: "off" });
    const seed = smokeServer.seed;
    if (!seed) throw new Error("Account setup smoke needs a disposable setup token");
    const username = "setup-form-reader";
    const password = "setup-form-password-1234";
    await gotoExpectStatus(page, "/docs");
    const initialURL = page.url();
    await plantNoReloadMarker(page);
    await page.getByRole("button", { name: "Set up an account", exact: true }).click();
    const setup = page.getByRole("form", { name: "Set up an account" });
    await expect(page.getByRole("form", { name: "Sign in" })).toHaveCount(0);
    await setup.getByLabel("Setup token").fill(seed.setupToken);
    await setup.getByLabel("Username").fill(username);
    await setup.getByLabel("Password").fill(password);
    const submitted = page.waitForResponse((response) => response.url() === `${smokeServer.baseURL}/api/v1/setup/consume` && response.request().method() === "POST");
    await setup.getByRole("button", { name: "Create account", exact: true }).click();
    const response = await submitted;
    expect(response.status()).toBe(201);
    expect((await response.request().allHeaders())["content-type"]).toBe("application/json");
    await expect(page.getByRole("status").filter({ hasText: "Account created. You are signed in." })).toBeVisible();
    await expect(page.getByRole("button", { name: "Sign out", exact: true })).toBeVisible();
    await expect(setup).toHaveCount(0);
    await expect(page).toHaveURL(initialURL);
    await expectNoReload(page);
    await page.getByRole("button", { name: "Sign out", exact: true }).click();
    const login = page.getByRole("form", { name: "Sign in" });
    await expect(login).toBeVisible();
    await login.getByLabel("Username").fill(username);
    await login.getByLabel("Password").fill(password);
    await login.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(page.getByRole("status").filter({ hasText: "Signed in. Your open drafts are still here." })).toBeVisible();
    await expect(page.getByRole("button", { name: "Sign out", exact: true })).toBeVisible();
    await expect(page).toHaveURL(initialURL);
    await expectNoReload(page);
  });
});

credentialTest("a real cross-site plain form cannot establish a builtin session, then normal JSON sign-in succeeds", async ({ page, request, smokeServer, trace, screenshot, video }, testInfo) => {
  expect({ trace, screenshot, video }).toEqual({ trace: "off", screenshot: "off", video: "off" });
  const seed = smokeServer.seed;
  if (!seed) throw new Error("Login boundary smoke needs disposable bootstrap credentials");
  const username = "attacker";
  const password = "knownPassword=";
  const setup = await request.post("/api/v1/setup/consume", { data: { token: seed.setupToken, username, password } });
  expect(setup.status()).toBe(201);
  expect(await page.context().cookies(smokeServer.baseURL)).toEqual([]);
  const loginURL = `${smokeServer.baseURL}/api/v1/login`;
  const formBody = '{"username":"attacker","password":"knownPassword="}\r\n';
  const source = createServer((_request, response) => {
    response.writeHead(200, { "Content-Type": "text/html; charset=UTF-8" });
    response.end(`<!doctype html><html><body>
      <form method="POST" enctype="text/plain" action="${loginURL}">
        <input type="hidden" name='{"username":"attacker","password":"knownPassword' value='"}'>
        <button type="submit">Submit login form</button>
      </form></body></html>`);
  });
  await new Promise<void>((resolve, reject) => {
    source.once("error", reject);
    source.listen(0, "127.0.0.1", resolve);
  });
  try {
    const address = source.address();
    if (typeof address !== "object" || !address) throw new Error("Owned form listener has no address");
    const sourceURL = `http://localhost:${address.port}`;
    expect(new URL(sourceURL).origin).not.toBe(new URL(smokeServer.baseURL).origin);
    expect(new URL(sourceURL).hostname).not.toBe(new URL(smokeServer.baseURL).hostname);
    await page.goto(sourceURL);
    const submitted = page.waitForResponse((response) => response.url() === loginURL && response.request().method() === "POST");
    await page.getByRole("button", { name: "Submit login form", exact: true }).click();
    const response = await submitted;
    await response.finished();
    await page.waitForLoadState("domcontentloaded");
    const headers = await response.request().allHeaders();
    const cookies = await page.context().cookies(smokeServer.baseURL);
    const session = await page.evaluate(async () => (await fetch("/api/v1/session")).json());
    const observation = {
      sourceOrigin: new URL(sourceURL).origin,
      targetOrigin: new URL(smokeServer.baseURL).origin,
      requestOrigin: headers.origin,
      mediaType: headers["content-type"],
      bodyMatches: response.request().postData() === formBody,
      navigation: response.request().isNavigationRequest(),
      status: response.status(),
      setCookiePresent: (await response.allHeaders())["set-cookie"] !== undefined,
      targetSessionCookiePresent: cookies.some((cookie) => cookie.name === "pb_session"),
      authenticated: session.authenticated,
    };
    expect(observation.requestOrigin).toBe(new URL(sourceURL).origin);
    expect(observation.mediaType).toBe("text/plain");
    expect(observation.bodyMatches, "Exact real form body matches in memory").toBe(true);
    expect(JSON.stringify(observation).includes(password)).toBe(false);
    expect(observation.navigation).toBe(true);
    expect(observation.status).toBe(415);
    expect(observation.setCookiePresent).toBe(false);
    expect(observation.targetSessionCookiePresent).toBe(false);
    expect(observation.authenticated).toBe(false);
    console.info(`Login form navigation: ${JSON.stringify(observation)}`);
    await testInfo.attach("login-form-navigation", { body: Buffer.from(JSON.stringify(observation, null, 2)), contentType: "application/json" });

    await gotoExpectStatus(page, "/docs");
    const form = page.getByRole("form", { name: "Sign in" });
    await form.getByLabel("Username").fill(username);
    await form.getByLabel("Password").fill(password);
    const jsonLogin = page.waitForResponse((reply) => reply.url() === loginURL && reply.request().method() === "POST");
    await form.getByRole("button", { name: "Sign in", exact: true }).click();
    const signedIn = await jsonLogin;
    expect((await signedIn.request().allHeaders())["content-type"]).toBe("application/json");
    expect(signedIn.status()).toBe(200);
    await expect(page.getByRole("button", { name: "Sign out", exact: true })).toBeVisible();
  } finally {
    await new Promise<void>((resolve, reject) => {
      const deadline = setTimeout(() => reject(new Error("Owned form listener did not close")), 5_000);
      source.close((error) => {
        clearTimeout(deadline);
        if (error) reject(error);
        else resolve();
      });
      source.closeAllConnections();
    });
  }
});

credentialTest("builtin form signs in, keeps a dirty editor through sign-out and sign-in, and saves with fresh CSRF", async ({ page, request, smokeServer, trace, screenshot, video }) => {
  expect({ trace, screenshot, video }).toEqual({ trace: "off", screenshot: "off", video: "off" });
  const seed = smokeServer.seed;
  if (!seed) throw new Error("Builtin form smoke needs disposable bootstrap credentials");
  const username = "form-smoke-admin";
  const password = "form-smoke-password-1234";
  const setup = await request.post("/api/v1/setup/consume", { data: { token: seed.setupToken, username, password } });
  expect(setup.status()).toBe(201);
  // The real HTTP root redirects before React mounts. Its final document URL differs from a direct SPA-root test.
  const root = await request.get("/", { maxRedirects: 0 });
  expect(root.status()).toBe(302);
  expect(root.headers().location).toBe("/docs");
  console.info("Auth form smoke HTTP trace: GET / -> 302 /docs; sign-in preserves the resulting document URL.");
  await gotoExpectStatus(page, "/");
  const initialURL = page.url();
  expect(new URL(initialURL).pathname).toBe("/docs");
  const form = page.getByRole("form", { name: "Sign in" });
  await expect(form).toBeVisible();
  await form.getByLabel("Username").fill(username);
  await form.getByLabel("Password").fill("incorrect-password");
  await form.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("alert").filter({ hasText: "username or password" })).toBeVisible();
  await expect(form.getByLabel("Password")).toHaveValue("");
  await form.getByLabel("Password").fill(password);
  await form.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("button", { name: "Sign out", exact: true })).toBeVisible();
  await expect(page.locator("[data-pb-sidebar]")).toBeVisible();
  await expect(page.locator("[data-pb-sidebar]").getByRole("link", { name: "Welcome to Demo Docs", exact: true })).toBeVisible();
  await expect(page.locator("[data-pb-page-article]")).toBeVisible();
  await expect(page).toHaveURL(initialURL);

  await gotoExpectStatus(page, "/docs/guides/deploy-guide?mode=edit");
  const content = page.locator("[data-pb-codemirror] .cm-content");
  await expect(content).toBeVisible();
  await content.click();
  await page.keyboard.press("ControlOrMeta+End");
  const marker = "Form authentication preserves this unsaved draft.";
  await content.pressSequentially(`\n\n${marker}\n`);
  await plantNoReloadMarker(page);
  await page.getByRole("button", { name: "Sign out", exact: true }).click();
  await expect(form).toBeVisible();
  await expect(content).toContainText(marker);
  await form.getByLabel("Username").fill(username);
  await form.getByLabel("Password").fill(password);
  await form.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("button", { name: "Sign out", exact: true })).toBeVisible();
  await expect(content).toContainText(marker);
  await expectNoReload(page);
  const saved = page.waitForResponse((response) => response.request().method() === "PUT" && response.url().includes("/api/v1/pages/"));
  await page.locator("[data-pb-save]").click();
  expect((await saved).status()).toBe(200);
  await expect(page.locator("[data-pb-editor-notice]")).toBeVisible();
  await page.reload();
  await expect(content).toContainText(marker);
});
