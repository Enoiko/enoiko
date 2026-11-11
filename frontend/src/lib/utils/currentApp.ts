/**
 * Pure mapping: pathname → AppKey.
 *
 * Reads the first matching route prefix from `APPS` and returns that
 * app's key. Files is the default — it owns the catch-all routes
 * (photos, favorites, recent, trash, shared, music, search) and acts
 * as the fallback for system surfaces (`/`, `/account`, `/admin`,
 * `/profile`, `/notifications`) where the shell still renders tabs
 * but no app is "really" selected.
 *
 * Kept as a pure function (no $page import) so unit tests can call it
 * directly and the shell can call it from anywhere without a store
 * subscription. The shell translates `$page.url.pathname` into an
 * AppKey via this.
 */

import { APPS, type AppKey } from '$lib/config/apps';

export function currentApp(pathname: string): AppKey {
	for (const app of APPS) {
		for (const prefix of app.routePrefixes) {
			if (pathname === prefix || pathname.startsWith(prefix + '/')) {
				return app.key;
			}
		}
	}
	return 'files';
}
