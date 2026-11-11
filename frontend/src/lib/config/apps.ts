/**
 * App registry — single source of truth for the welded-tabs shell.
 *
 * Each entry declares one "app" surfaced in the topbar: Files, Mail,
 * Calendars, Contacts. The shell uses this list to render the tab
 * row, dispatch the per-app sidebar, and translate a route back to
 * "which app am I in". The three-state model from
 * `docs/plan/shell-tabbed.md` lives here:
 *
 *   - `enabledFlag` names the server feature flag that gates the tab's
 *     visibility; `false` on the wire hides the tab entirely.
 *   - `ready` is the FE/BE actually-implemented bit. `true` = the tab
 *     is clickable; `false` = the tab renders grayed with a tooltip
 *     and `aria-disabled`. Flip to `true` in one line when the feature
 *     ships end to end.
 *
 * Files is always `enabledFlag: null` because it has no "is-enabled"
 * flag today — it is OxiCloud's core surface and can't be turned off.
 */

import type { FeaturesDto } from '$lib/api/generated/openapi/types.gen';

export type AppKey = 'files' | 'mail' | 'calendars' | 'contacts';

export interface AppConfig {
	key: AppKey;
	/** i18n key under `nav.`, falls back to the default label. */
	labelKey: string;
	defaultLabel: string;
	/** Icon name registered in `lib/icons/registry.ts`. */
	icon: string;
	/** Primary route the tab navigates to when clicked. */
	route: string;
	/** Route prefixes (incl. the primary) that count as "inside this app". */
	routePrefixes: string[];
	/** Feature flag that gates visibility; null = always visible. */
	enabledFlag: keyof FeaturesDto | null;
	/** Is the feature implemented end-to-end today? */
	ready: boolean;
}

export const APPS: readonly AppConfig[] = [
	{
		key: 'files',
		labelKey: 'nav.files',
		defaultLabel: 'Files',
		icon: 'folder',
		route: '/files',
		// Files owns the historical Library/Sharing/Trash group — every
		// one of these routes lives inside its sidebar.
		routePrefixes: [
			'/files',
			'/photos',
			'/favorites',
			'/recent',
			'/trash',
			'/shared',
			'/shared-with-me',
			'/music',
			'/player',
			'/search'
		],
		enabledFlag: null,
		ready: true
	},
	{
		key: 'mail',
		labelKey: 'nav.mail',
		defaultLabel: 'Mail',
		icon: 'envelope',
		route: '/mail',
		routePrefixes: ['/mail'],
		enabledFlag: 'mail',
		// Placeholder — flip to true when the mail backend + FE land.
		ready: false
	},
	{
		key: 'calendars',
		labelKey: 'nav.calendars',
		defaultLabel: 'Calendars',
		icon: 'calendar',
		route: '/calendars',
		routePrefixes: ['/calendars'],
		enabledFlag: 'calendars',
		// Placeholder — flip to true with PR #853.
		ready: false
	},
	{
		key: 'contacts',
		labelKey: 'nav.contacts',
		defaultLabel: 'Contacts',
		icon: 'id-card',
		route: '/contacts',
		// Groups moves under the Contacts app per shell-tabbed.md; its
		// URL stays `/groups` so existing links survive.
		routePrefixes: ['/contacts', '/groups'],
		enabledFlag: 'contacts',
		ready: true
	}
] as const;
