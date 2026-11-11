<!--
	Mail — placeholder page. The tab is grayed in the shell's
	`AppTabs` via `ready: false` in `lib/config/apps.ts`, so this
	is only reached by typing `/mail` into the address bar. Renders
	a "Coming soon" shell rather than a SvelteKit 404.

	When the mail backend lands, flip Mail's `ready` to true in
	`apps.ts` and replace this body with the real inbox view.
-->
<script lang="ts">
	import Icon from '$lib/icons/Icon.svelte';
	import { t } from '$lib/i18n/index.svelte';
</script>

<svelte:head>
	<title>{t('nav.mail', 'Mail')} · OxiCloud</title>
</svelte:head>

<section class="placeholder">
	<Icon name="envelope" />
	<h1>{t('nav.mail', 'Mail')}</h1>
	<p>{t('nav.coming_soon', 'Coming soon.')}</p>
</section>

<style>
	.placeholder {
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: 0.75rem;
		padding: 4rem 1rem;
		color: var(--color-text-muted);
		text-align: center;
	}

	.placeholder h1 {
		margin: 0;
		font-size: 1.5rem;
		font-weight: 600;
		color: var(--color-text);
	}

	.placeholder p {
		margin: 0;
	}
</style>
