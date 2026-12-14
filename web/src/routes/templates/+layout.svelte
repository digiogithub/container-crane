<script lang="ts">
	import type { Snippet } from 'svelte';
	import { page } from '$app/state';
	import { templatesNav } from '#lib/commands/navigation.ts';

	let { children }: { children: Snippet } = $props();
</script>

<nav class="tabs" aria-label="Templates">
	{#each templatesNav as item (item.id)}
		<a href={item.href} aria-current={page.url.pathname.startsWith(item.href) ? 'page' : undefined}>{item.label}</a>
	{/each}
</nav>

{@render children()}
