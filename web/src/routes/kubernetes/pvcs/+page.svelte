<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import type { Column } from '#lib/components/table.ts';
	import { age, kube, yamlHref, type PersistentVolumeClaim } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';

	const api = kube(envs.selectedId!);
	const ns = kubeNs.current;
	const columns: Column<PersistentVolumeClaim>[] = [
		{ id: 'name', header: 'Name', value: (c) => c.metadata.name, width: 'minmax(160px, 1.5fr)' },
		{ id: 'namespace', header: 'Namespace', value: (c) => c.metadata.namespace ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'status', header: 'Status', value: (c) => c.status?.phase ?? '', width: '100px' },
		{ id: 'volume', header: 'Volume', value: (c) => c.spec?.volumeName ?? '', width: 'minmax(140px, 1.5fr)' },
		{ id: 'capacity', header: 'Capacity', value: (c) => c.status?.capacity?.storage ?? c.spec?.resources?.requests?.storage ?? '', width: '90px', align: 'end' },
		{ id: 'modes', header: 'Access modes', value: (c) => (c.spec?.accessModes ?? []).join(', '), width: '140px' },
		{ id: 'class', header: 'Storage class', value: (c) => c.spec?.storageClassName ?? '', width: '120px' },
		{ id: 'age', header: 'Age', value: (c) => c.metadata.creationTimestamp ?? '', format: (c) => age(c.metadata.creationTimestamp), width: '70px', align: 'end' }
	];
</script>

<ResourceList title="Volume claims" load={() => api.pvcs(ns)} {columns} key={(c) => c.metadata.uid}>
	{#snippet cell(c, column)}
		{#if column.id === 'name'}
			<a href={yamlHref('persistentvolumeclaims', c.metadata)}>{c.metadata.name}</a>
		{:else if column.id === 'status'}
			<Badge tone={c.status?.phase === 'Bound' ? 'ok' : c.status?.phase === 'Pending' ? 'warn' : 'danger'}>{c.status?.phase ?? '?'}</Badge>
		{:else}{column.format ? column.format(c) : String(column.value(c) ?? '')}{/if}
	{/snippet}
</ResourceList>
