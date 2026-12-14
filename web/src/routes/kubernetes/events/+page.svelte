<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import type { Column } from '#lib/components/table.ts';
	import { age, kube, type KubeEvent } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { dateTime } from '#lib/format.ts';

	const api = kube(envs.selectedId!);
	const ns = kubeNs.current;
	const last = (e: KubeEvent) => e.lastTimestamp ?? e.eventTime ?? e.metadata.creationTimestamp ?? '';
	const object = (e: KubeEvent) => `${e.involvedObject?.kind ?? ''}/${e.involvedObject?.name ?? ''}`;

	const columns: Column<KubeEvent>[] = [
		{ id: 'last', header: 'Last seen', value: last, format: (e) => age(last(e)), width: '90px' },
		{ id: 'type', header: 'Type', value: (e) => e.type ?? '', width: '90px' },
		{ id: 'reason', header: 'Reason', value: (e) => e.reason ?? '', width: 'minmax(110px, 1fr)' },
		{ id: 'object', header: 'Object', value: object, width: 'minmax(160px, 1.5fr)' },
		{ id: 'namespace', header: 'Namespace', value: (e) => e.metadata.namespace ?? '', width: 'minmax(90px, 0.8fr)' },
		{ id: 'message', header: 'Message', value: (e) => e.message ?? '', width: 'minmax(240px, 3fr)' },
		{ id: 'count', header: 'Count', value: (e) => e.count ?? 1, width: '60px', align: 'end' }
	];
	const newestFirst = (rows: KubeEvent[]) => rows.slice().sort((a, b) => Date.parse(last(b)) - Date.parse(last(a)));
</script>

<ResourceList title="Events" load={() => api.events(ns)} {columns} key={(e) => e.metadata.uid} transform={newestFirst} interval={5000}>
	{#snippet cell(e, column)}
		{#if column.id === 'type'}
			<Badge tone={e.type === 'Warning' ? 'warn' : 'muted'}>{e.type ?? ''}</Badge>
		{:else if column.id === 'last'}
			<span title={dateTime(last(e))}>{age(last(e))}</span>
		{:else if column.id === 'message'}
			<span title={e.message}>{e.message}</span>
		{:else}
			{String(column.value(e) ?? '')}
		{/if}
	{/snippet}
</ResourceList>
