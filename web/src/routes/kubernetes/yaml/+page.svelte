<script lang="ts">
	import { page } from '$app/state';
	import KubeYaml from '#lib/components/KubeYaml.svelte';
	import YamlEdit from './YamlEdit.svelte';
	import { editAppHref, type WorkloadKind } from '#lib/kube-app.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';

	const path = $derived(page.url.searchParams.get('path') ?? '');
	const segments = $derived(path.split('/').filter(Boolean));
	const name = $derived(segments.slice(-1)[0] ?? '');
	const kind = $derived(segments.slice(-2)[0] ?? '');
	const namespace = $derived(segments.includes('namespaces') ? (segments[segments.indexOf('namespaces') + 1] ?? '') : '');
	// Only plain Kubernetes API object paths: no dot segments, encodings or queries.
	const valid = $derived(/^\/apis?\/[A-Za-z0-9._\-/]+$/.test(path) && !path.split('/').some((s) => s === '..' || s === '.'));
	const workload = $derived<WorkloadKind | null>(
		path.startsWith('/apis/apps/v1/namespaces/') ? (({ deployments: 'Deployment', statefulsets: 'StatefulSet', daemonsets: 'DaemonSet' }) as Record<string, WorkloadKind>)[kind] ?? null : null
	);
	let editing = $state(false);
	let version = $state(0);
</script>

<svelte:head><title>{name} · YAML · container-crane</title></svelte:head>

<div class="page-header">
	<h1><button type="button" class="crumb" onclick={() => history.back()}>Back</button> / {kind} / {name}</h1>
	{#if valid && !editing}
		<div class="btn-row">
			{#if workload}<a class="btn" href={editAppHref(workload, namespace, name)}>Edit in form</a>{/if}
			<button class="btn" type="button" onclick={() => (editing = true)}>Edit YAML</button>
		</div>
	{/if}
</div>

<div class="fill">
	{#if !valid}
		<p class="muted">No object selected.</p>
	{:else if editing}
		{#key path}<YamlEdit
				env={envs.selectedId!}
				{path}
				ondone={(changed) => {
					editing = false;
					if (changed) version++;
				}}
			/>{/key}
	{:else}
		{#key `${path}#${version}`}<KubeYaml env={envs.selectedId!} {path} />{/key}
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
