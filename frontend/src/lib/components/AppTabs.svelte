<!--
	App tabs — the welded folder-tab row for the topbar (proposal H from
	`docs/plan/shell-tabbed.md`).

	Reads `$page.url.pathname` through `currentApp()` to decide which
	tab is active and visually welds that tab to the sidebar below
	(the active tab borrows the sidebar's background color and drops
	its bottom border, overlapping the topbar's border by 1 px).

	Each tab's visibility and clickability come from `APPS` in
	`lib/config/apps.ts`:
	  - `enabledFlag` = null OR `serverConfig.features[enabledFlag]` true
	    → tab is rendered.
	  - `ready` true → tab is clickable; false → tab is grayed,
	    `aria-disabled`, and clicking is a no-op.

	A tooltip on grayed tabs reads "Not available yet" so a caller
	who hovers understands why the click did nothing.
-->
<script lang="ts">
	import { page } from '$app/stores';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import Icon from '$lib/icons/Icon.svelte';
	import { t } from '$lib/i18n/index.svelte';
	import { serverConfig } from '$lib/stores/serverConfig.svelte';
	import { APPS, type AppConfig, type AppKey } from '$lib/config/apps';
	import { currentApp } from '$lib/utils/currentApp';

	const active = $derived(currentApp($page.url.pathname));

	// Filter out tabs whose feature flag is off. `enabledFlag: null`
	// means "always visible" (Files).
	const visibleTabs = $derived<AppConfig[]>(
		APPS.filter((a) => a.enabledFlag === null || serverConfig.features[a.enabledFlag] === true)
	);

	/** Route-literal lookup — keeps `resolve()`'s route-union type
	 *  checking without widening `AppConfig.route` to `string`. */
	function routeFor(key: AppKey): string {
		switch (key) {
			case 'files':
				return resolve('/files');
			case 'mail':
				return resolve('/mail');
			case 'calendars':
				return resolve('/calendars');
			case 'contacts':
				return resolve('/contacts');
		}
	}

	function onClick(app: AppConfig, e: MouseEvent) {
		if (!app.ready) {
			e.preventDefault();
			return;
		}
		if (active === app.key) return; // no-op on re-click
		// `routeFor()` already runs each route through `resolve()`; the
		// lint rule checks lexically and misses the indirection.
		// eslint-disable-next-line svelte/no-navigation-without-resolve
		void goto(routeFor(app.key));
	}
</script>

<div class="app-tabs" role="tablist" aria-label={t('nav.apps', 'Apps')}>
	{#each visibleTabs as app (app.key)}
		{@const isActive = app.key === active}
		<button
			type="button"
			role="tab"
			class="app-tab"
			class:app-tab--on={isActive}
			class:app-tab--disabled={!app.ready}
			aria-selected={isActive}
			aria-disabled={!app.ready}
			tabindex={app.ready ? 0 : -1}
			title={app.ready
				? t(app.labelKey, app.defaultLabel)
				: t('nav.app_unavailable', 'Not available yet')}
			data-testid={`appshell-tab-${app.key}`}
			onclick={(e) => onClick(app, e)}
		>
			<Icon name={app.icon} />
			<span class="app-tab__label">{t(app.labelKey, app.defaultLabel)}</span>
		</button>
	{/each}
</div>

<style>
	.app-tabs {
		display: flex;
		gap: 2px;
		align-items: flex-end;
		min-width: 0;
	}

	.app-tab {
		display: inline-flex;
		align-items: center;
		gap: 7px;
		padding: 7px 12px;
		border: 1px solid transparent;
		border-radius: 6px 6px 0 0;
		background: transparent;
		color: var(--color-text-muted);
		cursor: pointer;
		font: inherit;
		font-size: 0.875rem;
		white-space: nowrap;
		/* Overlap the topbar's bottom border by 1 px so the active
		   tab's background can erase the seam under itself. */
		margin-bottom: -1px;
	}

	.app-tab:hover:not(.app-tab--disabled) {
		background: var(--color-sidebar-hover-bg);
		color: var(--color-text);
	}

	.app-tab:focus-visible {
		outline: 2px solid var(--color-focus-ring);
		outline-offset: 2px;
	}

	.app-tab--on {
		/* The weld: active tab's background matches the sidebar; its
		   bottom border is the same color, erasing the topbar seam. */
		background: var(--color-sidebar-bg-from);
		color: var(--color-text);
		border-color: var(--color-border);
		border-bottom-color: var(--color-sidebar-bg-from);
		font-weight: 500;
	}

	.app-tab--disabled {
		opacity: 0.45;
		cursor: not-allowed;
	}

	.app-tab__label {
		/* At narrow widths the shell can hide the label by adding
		   `.app-tabs--compact` on the wrapper; kept as a separate rule
		   so the responsive trigger lives outside this component. */
		transition:
			max-width 0.15s ease,
			opacity 0.15s ease;
	}

	@media (prefers-reduced-motion: reduce) {
		.app-tab__label {
			transition: none;
		}
	}
</style>
