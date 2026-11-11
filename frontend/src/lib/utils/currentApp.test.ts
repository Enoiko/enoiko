/**
 * `currentApp` prefix-matching pins. Each app's own route obviously
 * maps to its key; the load-bearing cases are the Files catch-all
 * routes (photos, favorites, trash, …) and the Groups-under-Contacts
 * rule from `docs/plan/shell-tabbed.md`.
 */

import { describe, it, expect } from 'vitest';
import { currentApp } from './currentApp';

describe('currentApp', () => {
	it('maps each app root to its key', () => {
		expect(currentApp('/files')).toBe('files');
		expect(currentApp('/mail')).toBe('mail');
		expect(currentApp('/calendars')).toBe('calendars');
		expect(currentApp('/contacts')).toBe('contacts');
	});

	it('descends into subpaths', () => {
		expect(currentApp('/files/some/path')).toBe('files');
		expect(currentApp('/contacts/abc-123')).toBe('contacts');
		expect(currentApp('/mail/inbox')).toBe('mail');
	});

	it('maps every Files-catchall route to files', () => {
		// These existed as top-level sidebar entries in the pre-shell
		// layout. Pin them explicitly — a regression that drops any
		// entry from the Files `routePrefixes` would silently reassign
		// them to the fallback and visually change which tab is lit.
		for (const path of [
			'/photos',
			'/favorites',
			'/recent',
			'/trash',
			'/shared',
			'/shared-with-me',
			'/music',
			'/player',
			'/search'
		]) {
			expect(currentApp(path), path).toBe('files');
			expect(currentApp(path + '/x'), path + '/x').toBe('files');
		}
	});

	it('maps /groups to Contacts', () => {
		// The shell-tabbed plan moves Groups under Contacts without
		// changing the URL. A regression that drops the `/groups`
		// prefix would light the Files tab on the Groups page.
		expect(currentApp('/groups')).toBe('contacts');
		expect(currentApp('/groups/42')).toBe('contacts');
	});

	it('falls back to files for system surfaces', () => {
		// `/`, `/account`, `/admin`, `/profile`, `/notifications`,
		// `/login`, `/upgrade` have no app context. Files is the safe
		// default: the shell still renders tabs but no app is "really"
		// selected.
		for (const path of ['/', '/account', '/admin', '/profile', '/notifications', '/login']) {
			expect(currentApp(path), path).toBe('files');
		}
	});

	it('does not false-match on word-overlap prefixes', () => {
		// `/filesystem` must NOT match `/files` — prefix check includes
		// the trailing slash boundary. A loose `startsWith` without the
		// slash would collapse unrelated namespaces into one app.
		expect(currentApp('/filesystem')).toBe('files'); // fallback, not prefix-match
		expect(currentApp('/mailbox-settings')).toBe('files'); // fallback
	});
});
