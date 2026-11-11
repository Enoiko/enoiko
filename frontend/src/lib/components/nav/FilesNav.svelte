<!--
	Files app sidebar — placeholder.

	The real content (Recent / Library / Sharing / Trash groups,
	Music, Shares) migrates in from `AppShell.svelte` in step 4 of
	`docs/plan/shell-tabbed.md`. This stub exists so the shell
	compiles and the tab click sequence is testable before the big
	extraction lands.
-->
<script lang="ts">
	import { t } from '$lib/i18n/index.svelte';
</script>

<div class="files-nav-stub">
	<p>{t('nav.files_nav_stub', 'Files navigation goes here')}</p>
</div>

<style>
	.files-nav-stub {
		padding: 1rem;
		color: var(--color-text-muted);
		font-size: 0.8125rem;
	}
</style>
