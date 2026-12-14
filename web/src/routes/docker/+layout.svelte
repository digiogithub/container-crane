<script lang="ts">
	import type { Snippet } from 'svelte';
	import { page } from '$app/state';
	import EnvGate from '#lib/components/EnvGate.svelte';
	import { dockerNav } from '#lib/commands/navigation.ts';

	let { children: content }: { children: Snippet } = $props();
</script>

<nav class="tabs" aria-label="Docker">
	{#each dockerNav as item (item.id)}
		<a href={item.href} aria-current={page.url.pathname.startsWith(item.href) ? 'page' : undefined}>{item.label}</a>
	{/each}
</nav>

<EnvGate family="docker">
	{#snippet children()}
		{@render content()}
	{/snippet}
</EnvGate>
