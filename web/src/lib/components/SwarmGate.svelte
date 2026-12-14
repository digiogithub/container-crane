<script lang="ts">
	import type { Snippet } from 'svelte';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { swarmStore } from '#lib/stores/swarm.svelte.ts';
	import type { SwarmMembership } from '#lib/swarm.ts';

	/** Renders `children` when the selected Docker environment is a Swarm manager. */
	let { children }: { children: Snippet<[SwarmMembership]> } = $props();

	const env = $derived(envs.selectedId);
	const probe = $derived(swarmStore.probe(env));

	$effect(() => {
		if (env != null) void swarmStore.ensure(env);
	});
</script>

{#if !probe || probe.state === 'loading'}
	<p class="muted">Checking Swarm membership…</p>
{:else if probe.state === 'error'}
	<div class="card gate">
		<p class="form-error">Could not read the Docker host information: {probe.message}</p>
		<button class="btn" type="button" onclick={() => env != null && swarmStore.ensure(env, true)}>Retry</button>
	</div>
{:else if probe.membership.manager}
	{@render children(probe.membership)}
{:else}
	<div class="card gate">
		{#if probe.membership.active}
			<p>The selected environment <strong>{envs.selected?.name}</strong> is a Swarm <strong>worker</strong>. Swarm services, nodes, configs and secrets are managed through a manager node: add an environment that points at a manager.</p>
		{:else}
			<p>The selected environment <strong>{envs.selected?.name}</strong> is not part of a Swarm cluster.</p>
		{/if}
		<button class="btn" type="button" onclick={() => env != null && swarmStore.ensure(env, true)}>Check again</button>
	</div>
{/if}

<style>
	.gate p {
		margin: 0 0 10px;
	}
</style>
