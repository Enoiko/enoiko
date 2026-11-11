<!--
	Contacts app sidebar — placeholder.

	The real sidebar (address books list + Groups entry) arrives in
	step 5 of `docs/plan/shell-tabbed.md`.
-->
<script lang="ts">
	import { t } from '$lib/i18n/index.svelte';
</script>

<div class="contacts-nav-stub">
	<p>{t('nav.contacts_nav_stub', 'Contacts navigation goes here')}</p>
</div>

<style>
	.contacts-nav-stub {
		padding: 1rem;
		color: var(--color-text-muted);
		font-size: 0.8125rem;
	}
</style>
