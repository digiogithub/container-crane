<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import type { Column } from '#lib/components/table.ts';
	import { age, kube, yamlHref, type Namespace } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';

	const api = kube(envs.selectedId!);
	const columns: Column<Namespace>[] = [
		{ id: 'name', header: 'Name', value: (n) => n.metadata.name, width: 'minmax(200px, 2fr)' },
		{ id: 'status', header: 'Status', value: (n) => n.status?.phase ?? '', width: '140px' },
		{ id: 'age', header: 'Age', value: (n) => n.metadata.creationTimestamp ?? '', format: (n) => age(n.metadata.creationTimestamp), width: '90px', align: 'end' }
	];
</script>

<ResourceList title="Namespaces" load={() => api.namespaces()} {columns} key={(n) => n.metadata.uid}>
	{#snippet cell(n, column)}
		{#if column.id === 'name'}<a href={yamlHref('namespaces', n.metadata)}>{n.metadata.name}</a>{:else}{column.format ? column.format(n) : String(column.value(n) ?? '')}{/if}
	{/snippet}
</ResourceList>
