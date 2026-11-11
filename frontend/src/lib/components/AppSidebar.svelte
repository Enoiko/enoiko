<!--
	Per-app sidebar dispatcher. Reads `$page.url.pathname` through
	`currentApp()`, picks the matching per-app nav component, and
	renders it inside whatever wrapper the caller provides.

	Pure dispatch — zero styling of its own. The parent (today's
	`AppShell.svelte`) owns the `<aside>` chrome; this component just
	swaps the contents.
-->
<script lang="ts">
	import { page } from '$app/stores';
	import { currentApp } from '$lib/utils/currentApp';

	import FilesNav from './nav/FilesNav.svelte';
	import MailNav from './nav/MailNav.svelte';
	import CalendarsNav from './nav/CalendarsNav.svelte';
	import ContactsNav from './nav/ContactsNav.svelte';

	const app = $derived(currentApp($page.url.pathname));
</script>

{#if app === 'files'}
	<FilesNav />
{:else if app === 'mail'}
	<MailNav />
{:else if app === 'calendars'}
	<CalendarsNav />
{:else if app === 'contacts'}
	<ContactsNav />
{/if}
