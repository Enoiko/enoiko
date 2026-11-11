<!--
	Mail app sidebar — placeholder.

	The Mail tab is grayed via `ready: false` in `apps.ts`, so this
	is only reached by an operator who opened `/mail` directly. It
	shows a "Coming soon" shell rather than a SvelteKit 404.
-->
<script lang="ts">
	import { t } from '$lib/i18n/index.svelte';
</script>

<div class="mail-nav-stub">
	<p class="mail-nav-stub__title">{t('nav.mail', 'Mail')}</p>
	<p class="mail-nav-stub__hint">
		{t('nav.coming_soon', 'Coming soon.')}
	</p>
</div>

<style>
	.mail-nav-stub {
		padding: 1rem;
		color: var(--color-text-muted);
	}

	.mail-nav-stub__title {
		margin: 0 0 0.25rem;
		font-size: 0.875rem;
		font-weight: 600;
		color: var(--color-text);
	}

	.mail-nav-stub__hint {
		margin: 0;
		font-size: 0.8125rem;
	}
</style>
