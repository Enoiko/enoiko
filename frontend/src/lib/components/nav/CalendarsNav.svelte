<!--
	Calendars app sidebar — placeholder.

	Same shape as MailNav. The Calendars tab is grayed via
	`ready: false` in `apps.ts`; the real sidebar (calendars list +
	filters) arrives with PR #853.
-->
<script lang="ts">
	import { t } from '$lib/i18n/index.svelte';
</script>

<div class="calendars-nav-stub">
	<p class="calendars-nav-stub__title">{t('nav.calendars', 'Calendars')}</p>
	<p class="calendars-nav-stub__hint">
		{t('nav.coming_soon', 'Coming soon.')}
	</p>
</div>

<style>
	.calendars-nav-stub {
		padding: 1rem;
		color: var(--color-text-muted);
	}

	.calendars-nav-stub__title {
		margin: 0 0 0.25rem;
		font-size: 0.875rem;
		font-weight: 600;
		color: var(--color-text);
	}

	.calendars-nav-stub__hint {
		margin: 0;
		font-size: 0.8125rem;
	}
</style>
