/**
 * The SPA under a URL base path (#189).
 *
 * `OXICLOUD_BASE_PATH` reached the API in PR #116, but nothing proved the
 * FRONTEND follows it. The backend half is pinned elsewhere — the server
 * stamps `<base href>` (`web/mod.rs`, unit) and answers the prefixed surface
 * (`tests/api/public_share_base_path.hurl`). What neither can see is the URL
 * the browser actually requests, which is what this file asserts.
 *
 * Everything here drives the UI deliberately. A Playwright helper builds its
 * own URL — `browserFetch` issues a raw in-page `fetch` — so a helper-driven
 * assertion would be testing the helper's prefixing, not the SPA's. Only a
 * click goes through the app's own `apiFetch`/`withBase`.
 *
 * Runs only in base-path mode: `E2E_BASE_PATH=1` (basic specs) or `=all`.
 */
import type { Page } from '@playwright/test';
import { test, expect } from './coverage-helpers';
import { E2E_BASE_PATH, apiLogin } from './helpers';

test.skip(!E2E_BASE_PATH, 'base-path mode only — set E2E_BASE_PATH=1');

/** Unique per run, so a re-run never collides with a leftover folder. */
function uniq(p: string): string {
  return `${p}-${Date.now()}-${Math.floor(Math.random() * 1e4)}`;
}

/**
 * Requests the page issues, captured for the partition assertion below.
 *
 * Pathnames only: the origin is identical either way, so a full URL would make
 * a failure message longer without making it clearer.
 */
function recordRequests(page: Page): string[] {
  const seen: string[] = [];
  page.on('request', (req) => {
    try {
      seen.push(new URL(req.url()).pathname);
    } catch {
      // data:/blob: URLs have no pathname worth recording.
    }
  });
  return seen;
}

test('the shell, the API and a write all stay under the prefix', async ({ page }) => {
  const seen = recordRequests(page);

  await apiLogin(page);
  await page.goto('/files');

  // 1. The document itself is under the prefix. The navigation goes via
  //    `page.goto('/login')`, which the `page` fixture rewrites — so this also
  //    catches the fixture silently not applying it, which would make every
  //    other assertion here vacuous.
  expect(new URL(page.url()).pathname.startsWith(`${E2E_BASE_PATH}/`)).toBe(true);

  // 1a. The SERVER's `<base href>` rewrite. Distinct from the URL above: that
  //     is where Playwright navigated, this is what the server stamped into
  //     the shell (`AppShell::prepare`). Everything relative in the page
  //     anchors to it, and `portable-shell.mjs` derives SvelteKit's runtime
  //     prefix from it — `document.baseURI.replace(location.origin, '')` is
  //     string surgery on a URL that nothing else exercises.
  const baseURI = await page.evaluate(() => document.baseURI);
  expect(new URL(baseURI).pathname).toBe(`${E2E_BASE_PATH}/`);

  // 1b. SvelteKit's `base` is non-empty in a real page. Asserted through a
  //     rendered href rather than the `__sveltekit_<hash>` global, whose name
  //     is matched by regex in the injected script and would make this test
  //     brittle against a bootstrap rename. A prefixed href can only come from
  //     `base` being set, which is the injected script having run.
  const logoHref = await page.getByTestId('appshell-logo-link').getAttribute('href');
  expect(logoHref).toMatch(new RegExp(`^${E2E_BASE_PATH}/`));

  // 2. A WRITE through the real UI. Reads can succeed while a mutation fails:
  //    a POST carries the CSRF header and a DPoP proof, and the service worker
  //    that signs it is registered with `scope: base` — which only works if
  //    the server's `Service-Worker-Allowed` agrees. A folder that appears in
  //    the listing means the whole chain resolved under the prefix.
  const name = uniq('BasePath');
  await page.getByTestId('files-add-btn').click();
  await page.getByTestId('files-new-folder-btn').click();
  await page.getByTestId('dialog-host-prompt-input').fill(name);
  await page.getByTestId('dialog-host-submit-btn').click();
  await expect(page.getByTestId(name)).toBeVisible({ timeout: 15_000 });

  // 3. The partition: every API call the browser made is prefixed, and none
  //    went to the origin. Asserting only "some request was prefixed" would
  //    pass while half the app queried the wrong origin, which is the actual
  //    failure mode #189 is about.
  const api = seen.filter((p) => p.includes('/api/'));
  expect(api.length, 'the flow should have issued API requests').toBeGreaterThan(0);
  expect(api.filter((p) => !p.startsWith(`${E2E_BASE_PATH}/api/`))).toEqual([]);
});

/**
 * Cookie scope is a security boundary on a shared origin, not a detail.
 *
 * A prefixed deployment exists because something ELSE serves the origin. A
 * cookie at `Path=/` is sent to that something on every request — so the auth
 * cookie of this app would travel to an unrelated service the operator may not
 * control. `HttpOnly` stops scripts reading it; only `Path` stops the browser
 * SENDING it, which is the half that matters here.
 *
 * `cookie_auth.rs` builds every cookie through `cookie_path_with_base`
 * precisely so no call site can forget the prefix. This pins the outcome, from
 * the browser's side, where the attribute actually takes effect.
 *
 * It doubles as the diagnostic for the 401s this suite found: these are the
 * HttpOnly cookies a trace redacts and curl cannot fetch under DPoP, so a
 * failure here names the cookie and the path it was actually given.
 */
test('auth cookies never escape the base path', async ({ page, context }) => {
  await apiLogin(page);
  await page.goto('/files');

  const ours = (await context.cookies()).filter((c) => c.name.startsWith('oxicloud'));
  expect(ours.length, 'login should have set at least one oxicloud cookie').toBeGreaterThan(0);

  // `startsWith`, not equality: `/cloud` (root-scoped) and `/cloud/magic`
  // (the magic-link cookie) are both correctly scoped. What must never appear
  // is a bare `/`, which the origin's other tenants would receive.
  const escaped = ours.filter((c) => !c.path.startsWith(E2E_BASE_PATH));
  expect(
    escaped.map((c) => `${c.name} @ ${c.path}`),
    `every oxicloud cookie must be scoped to ${E2E_BASE_PATH}`,
  ).toEqual([]);
});

test('assets and locales load from the prefix, and nothing 404s', async ({ page }) => {
  // A missing asset does not fail a page the way a JS error does — the UI
  // renders with a fallback and looks fine. `fetchAsset` prefixes centrally,
  // so this guards the one helper every static load depends on.
  const missing: string[] = [];
  page.on('response', (res) => {
    if (res.status() === 404) missing.push(new URL(res.url()).pathname);
  });

  await apiLogin(page);
  await page.goto('/files');
  await expect(page.getByTestId('files-add-btn')).toBeVisible({ timeout: 15_000 });

  expect(missing, 'no request should 404 under the prefix').toEqual([]);
});
