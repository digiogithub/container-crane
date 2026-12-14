<script lang="ts">
	import type { Snippet } from 'svelte';
	import type { Environment } from '#lib/api/types.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { envFamily, kindLabel, type EnvFamily } from '#lib/stores/environments.ts';

	/** Renders `children` with the selected environment when it belongs to `family`. */
	let { family, children }: { family: EnvFamily; children: Snippet<[Environment]> } = $props();

	const env = $derived(envs.selected);
	const matching = $derived(envs.list.filter((e) => envFamily(e.kind) === family));
	const label = $derived(family === 'docker' ? 'Docker' : 'Kubernetes');
</script>

{#if !envs.loaded}
	{#if envs.error}
		<div class="card"><p class="form-error">Could not load environments: {envs.error.text}</p></div>
	{:else}
		<p class="muted">Loading environments…</p>
	{/if}
{:else if env && envFamily(env.kind) === family}
	{#key env.id}
		{@render children(env)}
	{/key}
{:else}
	<div class="card gate">
		{#if env}
			<p>The selected environment <strong>{env.name}</strong> is {kindLabel(env.kind)}, not {label}.</p>
		{:else}
			<p>No environment is selected.</p>
		{/if}
		{#if matching.length}
			<p class="muted">Switch to a {label} environment:</p>
			<div class="btn-row">
				{#each matching as e (e.id)}
					<button class="btn" type="button" onclick={() => envs.select(e.id)}>{e.name}</button>
				{/each}
			</div>
		{:else}
			<p class="muted">There is no {label} environment yet. <a href="/environments">Add one</a>.</p>
		{/if}
	</div>
{/if}

<style>
	.gate p {
		margin: 0 0 10px;
	}
</style>
