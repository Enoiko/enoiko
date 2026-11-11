<!--
	Calendars — placeholder page. Same shape as `/mail/+page.svelte`.
	Flip Calendars' `ready` to true in `lib/config/apps.ts` when
	PR #853 (CalDAV listing + Calendars UI) lands.
-->
<script lang="ts">
	import Icon from '$lib/icons/Icon.svelte';
	import { t } from '$lib/i18n/index.svelte';
</script>

<svelte:head>
	<title>{t('nav.calendars', 'Calendars')} · OxiCloud</title>
</svelte:head>

<section class="placeholder">
	<Icon name="calendar" />
	<h1>{t('nav.calendars', 'Calendars')}</h1>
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
