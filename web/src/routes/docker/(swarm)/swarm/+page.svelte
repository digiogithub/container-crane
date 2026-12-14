<script lang="ts">
	import { onMount } from 'svelte';
	import DataTable from '#lib/components/DataTable.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import LiveIndicator from '#lib/components/LiveIndicator.svelte';
	import type { Column } from '#lib/components/table.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import { swarm, type SwarmInspect, type SwarmNode } from '#lib/api/swarm.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { poll } from '#lib/stores/kube-namespace.svelte.ts';
	import { watchDockerEvents, type LiveState } from '#lib/stores/docker-events.ts';
	import { availabilityTone, clusterCounts, formatDuration, nodeName, nodeRoleLabel, nodeStateTone } from '#lib/swarm.ts';
	import { bytes, dateTime, shortId } from '#lib/format.ts';

	const env = envs.selectedId!;
	const api = swarm(env);

	let cluster = $state<SwarmInspect | null>(null);
	let nodes = $state<SwarmNode[]>([]);
	let loaded = $state(false);
	let error = $state<ApiError | null>(null);
	let live = $state<LiveState>('connecting');

	const counts = $derived(clusterCounts(nodes));

	async function load() {
		const [c, n] = await Promise.all([api.inspect({ quiet: true }), api.nodes()]);
		if (c.ok) cluster = c.data;
		if (n.ok) {
			nodes = n.data ?? [];
			error = null;
		} else error = n.error;
		loaded = true;
	}

	onMount(() => {
		const stopPoll = poll(() => void load(), 15_000);
		const stopEvents = watchDockerEvents(env, ['node'], () => void load(), (s) => (live = s));
		return () => {
			stopPoll();
			stopEvents();
		};
	});

	const columns: Column<SwarmNode>[] = [
		{ id: 'name', header: 'Hostname', value: nodeName, width: 'minmax(160px, 1.5fr)' },
		{ id: 'role', header: 'Role', value: nodeRoleLabel, width: '140px' },
		{ id: 'availability', header: 'Availability', value: (n) => n.Spec.Availability, width: '110px' },
		{ id: 'status', header: 'Status', value: (n) => n.Status.State, width: '110px' },
		{ id: 'engine', header: 'Engine', value: (n) => n.Description?.Engine?.EngineVersion ?? '', width: '100px' },
		{ id: 'addr', header: 'Address', value: (n) => n.Status.Addr ?? '', width: 'minmax(110px, 1fr)' },
		{ id: 'platform', header: 'Platform', value: (n) => [n.Description?.Platform?.OS, n.Description?.Platform?.Architecture].filter(Boolean).join('/'), width: '120px' },
		{
			id: 'resources',
			header: 'Resources',
			value: (n) => n.Description?.Resources?.NanoCPUs ?? 0,
			format: (n) => {
				const r = n.Description?.Resources;
				return r ? `${(r.NanoCPUs ?? 0) / 1e9} CPU · ${bytes(r.MemoryBytes)}` : '';
			},
			width: '150px',
			align: 'end'
		}
	];
</script>

<svelte:head><title>Swarm · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Swarm</h1>
	<div class="btn-row">
		<LiveIndicator state={live} />
		<button class="btn" type="button" onclick={load}>Refresh</button>
	</div>
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

<section class="card cluster">
	<h2>Cluster</h2>
	<dl class="props">
		<dt>ID</dt>
		<dd class="mono">{cluster?.ID ?? '…'}</dd>
		<dt>Nodes</dt>
		<dd>
			{counts.total} ({counts.managers} manager{counts.managers === 1 ? '' : 's'}, {counts.workers} worker{counts.workers === 1 ? '' : 's'}) · {counts.ready} ready
			{#if counts.unreachableManagers}<Badge tone="danger">{counts.unreachableManagers} manager{counts.unreachableManagers === 1 ? '' : 's'} unreachable</Badge>{/if}
		</dd>
		{#if cluster}
			<dt>Created</dt>
			<dd>{dateTime(cluster.CreatedAt)}</dd>
			<dt>Updated</dt>
			<dd>{dateTime(cluster.UpdatedAt)}</dd>
			<dt>Task history</dt>
			<dd>{cluster.Spec.Orchestration?.TaskHistoryRetentionLimit ?? '—'} tasks kept per slot</dd>
			<dt>Heartbeat</dt>
			<dd>{formatDuration(cluster.Spec.Dispatcher?.HeartbeatPeriod) || '—'}</dd>
			<dt>Certificate expiry</dt>
			<dd>{formatDuration(cluster.Spec.CAConfig?.NodeCertExpiry) || '—'}</dd>
			<dt>Manager autolock</dt>
			<dd>{cluster.Spec.EncryptionConfig?.AutoLockManagers ? 'on' : 'off'}</dd>
			{#if cluster.DefaultAddrPool?.length}
				<dt>Address pools</dt>
				<dd class="mono">{cluster.DefaultAddrPool.join(', ')} (/{cluster.SubnetSize})</dd>
			{/if}
			{#if cluster.DataPathPort}<dt>Data path port</dt><dd>{cluster.DataPathPort}</dd>{/if}
		{/if}
	</dl>
</section>

<h2 class="section-title">Nodes</h2>
<div class="fill">
	{#if loaded}
		<DataTable rows={nodes} {columns} key={(n) => n.ID} label="Nodes" filterPlaceholder="Filter nodes…">
			{#snippet cell(n, column)}
				{#if column.id === 'name'}
					<a href="/docker/swarm/nodes/{n.ID}" title={shortId(n.ID)}>{nodeName(n)}</a>
				{:else if column.id === 'availability'}
					<Badge tone={availabilityTone(n.Spec.Availability)}>{n.Spec.Availability}</Badge>
				{:else if column.id === 'status'}
					<Badge tone={nodeStateTone(n.Status.State)}>{n.Status.State}</Badge>
				{:else}
					{column.format ? column.format(n) : String(column.value(n) ?? '')}
				{/if}
			{/snippet}
		</DataTable>
	{:else if !error}
		<p class="muted">Loading nodes…</p>
	{/if}
</div>

<style>
	.cluster {
		margin-bottom: 16px;
	}
	h2 {
		margin: 0 0 10px;
		font-size: 15px;
	}
	.section-title {
		margin: 0 0 8px;
	}
	.fill {
		flex: 1;
		min-height: 260px;
	}
</style>
