<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import type { Column } from '#lib/components/table.ts';
	import { age, kube, yamlHref, type ConfigMap } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';

	const api = kube(envs.selectedId!);
	const ns = kubeNs.current;
	let selected = $state<ConfigMap | null>(null);
	let open = $state(false);

	const keys = (c: ConfigMap) => [...Object.keys(c.data ?? {}), ...Object.keys(c.binaryData ?? {})];
	const columns: Column<ConfigMap>[] = [
		{ id: 'name', header: 'Name', value: (c) => c.metadata.name, width: 'minmax(180px, 2fr)' },
		{ id: 'namespace', header: 'Namespace', value: (c) => c.metadata.namespace ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'keys', header: 'Keys', value: (c) => keys(c).join(', '), width: 'minmax(200px, 2fr)' },
		{ id: 'age', header: 'Age', value: (c) => c.metadata.creationTimestamp ?? '', format: (c) => age(c.metadata.creationTimestamp), width: '70px', align: 'end' }
	];
</script>

<ResourceList title="ConfigMaps" load={() => api.configMaps(ns)} {columns} key={(c) => c.metadata.uid}>
	{#snippet cell(c, column)}
		{#if column.id === 'name'}
			<button type="button" class="link" onclick={() => ((selected = c), (open = true))}>{c.metadata.name}</button>
		{:else}{column.format ? column.format(c) : String(column.value(c) ?? '')}{/if}
	{/snippet}
</ResourceList>

<Modal bind:open title="{selected?.metadata.namespace}/{selected?.metadata.name}" wide>
	{#if selected}
		{#each Object.entries(selected.data ?? {}) as [k, v] (k)}
			<h3 class="mono">{k}</h3>
			<pre class="json">{v}</pre>
		{:else}
			<p class="muted">No text data.</p>
		{/each}
		{#each Object.keys(selected.binaryData ?? {}) as k (k)}<p class="muted"><span class="mono">{k}</span>: binary data</p>{/each}
		<p><a href={yamlHref('configmaps', selected.metadata)}>View YAML</a></p>
	{/if}
</Modal>

<style>
	.link {
		padding: 0;
		border: 0;
		background: none;
		color: var(--accent);
		cursor: pointer;
	}
	h3 {
		margin: 12px 0 4px;
		font-size: 13px;
	}
	pre.json {
		max-height: 260px;
	}
</style>
