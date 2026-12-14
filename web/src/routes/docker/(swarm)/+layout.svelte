<script lang="ts">
	import type { Snippet } from 'svelte';
	import SwarmGate from '#lib/components/SwarmGate.svelte';

	let { children: content }: { children: Snippet } = $props();
</script>

<SwarmGate>
	{#snippet children()}
		{@render content()}
	{/snippet}
</SwarmGate>
