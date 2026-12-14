<script lang="ts">
	import type { Snippet } from 'svelte';
	import { page } from '$app/state';
	import EnvGate from '#lib/components/EnvGate.svelte';
	import { dockerNav, navVisible } from '#lib/commands/navigation.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { swarmStore } from '#lib/stores/swarm.svelte.ts';

	let { children: content }: { children: Snippet } = $props();

	const manager = $derived(swarmStore.isManager(envs.selectedId));
</script>

<nav class="tabs" aria-label="Docker">
	{#each dockerNav.filter((i) => navVisible(i, manager)) as item (item.id)}
		<a href={item.href} aria-current={page.url.pathname.startsWith(item.href) ? 'page' : undefined}>{item.label}</a>
	{/each}
</nav>

<EnvGate family="docker">
	{#snippet children()}
		{@render content()}
	{/snippet}
</EnvGate>
