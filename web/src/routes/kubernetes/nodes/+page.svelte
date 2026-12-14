<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import type { Column } from '#lib/components/table.ts';
	import { age, kube, nodeReady, type Node } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';

	const api = kube(envs.selectedId!);
	const roles = (n: Node) =>
		Object.keys(n.metadata.labels ?? {})
			.filter((l) => l.startsWith('node-role.kubernetes.io/'))
			.map((l) => l.slice('node-role.kubernetes.io/'.length))
			.join(', ') || '—';
	const ip = (n: Node) => n.status?.addresses?.find((a) => a.type === 'InternalIP')?.address ?? '';

	const columns: Column<Node>[] = [
		{ id: 'name', header: 'Name', value: (n) => n.metadata.name, width: 'minmax(180px, 2fr)' },
		{ id: 'status', header: 'Status', value: (n) => (nodeReady(n) ? 'Ready' : 'NotReady'), width: '110px' },
		{ id: 'roles', header: 'Roles', value: roles, width: 'minmax(120px, 1fr)' },
		{ id: 'version', header: 'Version', value: (n) => n.status?.nodeInfo?.kubeletVersion ?? '', width: '130px' },
		{ id: 'ip', header: 'Internal IP', value: ip, width: '130px' },
		{ id: 'cpu', header: 'CPU', value: (n) => n.status?.capacity?.cpu ?? '', width: '60px', align: 'end' },
		{ id: 'os', header: 'OS image', value: (n) => n.status?.nodeInfo?.osImage ?? '', width: 'minmax(140px, 1fr)' },
		{ id: 'age', header: 'Age', value: (n) => n.metadata.creationTimestamp ?? '', format: (n) => age(n.metadata.creationTimestamp), width: '70px', align: 'end' }
	];
</script>

<ResourceList title="Nodes" load={() => api.nodes()} {columns} key={(n) => n.metadata.uid}>
	{#snippet cell(n, column)}
		{#if column.id === 'name'}
			<a href="/kubernetes/nodes/{encodeURIComponent(n.metadata.name)}">{n.metadata.name}</a>
			{#if n.spec?.unschedulable}<Badge tone="warn">cordoned</Badge>{/if}
		{:else if column.id === 'status'}
			<Badge tone={nodeReady(n) ? 'ok' : 'danger'}>{nodeReady(n) ? 'Ready' : 'NotReady'}</Badge>
		{:else}
			{column.format ? column.format(n) : String(column.value(n) ?? '')}
		{/if}
	{/snippet}
</ResourceList>
