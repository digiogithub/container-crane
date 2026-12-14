<script lang="ts">
	import { page } from '$app/state';
	import KubeYaml from '#lib/components/KubeYaml.svelte';
	import { envs } from '#lib/stores/environments.svelte.ts';

	const path = $derived(page.url.searchParams.get('path') ?? '');
	const name = $derived(path.split('/').filter(Boolean).slice(-1)[0] ?? '');
	const kind = $derived(path.split('/').filter(Boolean).slice(-2)[0] ?? '');
	// Only plain Kubernetes API object paths: no dot segments, encodings or queries.
	const valid = $derived(/^\/apis?\/[A-Za-z0-9._\-/]+$/.test(path) && !path.split('/').some((s) => s === '..' || s === '.'));
</script>

<svelte:head><title>{name} · YAML · container-crane</title></svelte:head>

<div class="page-header">
	<h1><button type="button" class="crumb" onclick={() => history.back()}>Back</button> / {kind} / {name}</h1>
</div>

<div class="fill">
	{#if valid}
		{#key path}<KubeYaml env={envs.selectedId!} {path} />{/key}
	{:else}
		<p class="muted">No object selected.</p>
	{/if}
</div>

<style>
	.crumb {
		padding: 0;
		border: 0;
		background: none;
		color: var(--fg-muted);
		font: inherit;
		font-weight: normal;
		cursor: pointer;
	}
	.fill {
		flex: 1;
		min-height: 0;
		display: flex;
		flex-direction: column;
	}
</style>
