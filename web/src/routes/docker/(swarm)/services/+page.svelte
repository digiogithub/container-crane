<script lang="ts">
	import { onMount } from 'svelte';
	import DataTable from '#lib/components/DataTable.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import Icon from '#lib/components/Icon.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import LiveIndicator from '#lib/components/LiveIndicator.svelte';
	import { ICONS } from '#lib/components/icons.ts';
	import type { Column } from '#lib/components/table.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import { swarm, type Service } from '#lib/api/swarm.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { poll } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { watchDockerEvents, type LiveState } from '#lib/stores/docker-events.ts';
	import { runningTasksByService, serviceImage, serviceMode, servicePorts, serviceReplicas, serviceStack } from '#lib/swarm.ts';
	import { age, dateTime } from '#lib/format.ts';

	const env = envs.selectedId!;
	const api = swarm(env);

	let rows = $state<Service[]>([]);
	let running = $state<Map<string, number>>(new Map());
	let loaded = $state(false);
	let error = $state<ApiError | null>(null);
	let live = $state<LiveState>('connecting');
	let busy = $state<Record<string, boolean>>({});
	let stackFilter = $state('');

	const stacks = $derived([...new Set(rows.map((s) => serviceStack(s.Spec)).filter(Boolean))].sort());
	const visible = $derived(stackFilter ? rows.filter((s) => serviceStack(s.Spec) === stackFilter) : rows);
	const replicas = (s: Service) => serviceReplicas(s, running.get(s.ID));

	async function load() {
		const r = await api.services();
		if (r.ok) {
			rows = r.data ?? [];
			error = null;
			// Engines older than API 1.41 do not report ServiceStatus: count running tasks.
			if (rows.some((s) => !s.ServiceStatus)) {
				const t = await api.tasks({ 'desired-state': ['running'] }, { quiet: true });
				if (t.ok) running = runningTasksByService(t.data ?? []);
			}
		} else error = r.error;
		loaded = true;
	}

	onMount(() => {
		const stopPoll = poll(() => void load(), 10_000);
		const stopEvents = watchDockerEvents(env, ['service'], () => void load(), (s) => (live = s));
		return () => {
			stopPoll();
			stopEvents();
		};
	});

	const columns: Column<Service>[] = [
		{ id: 'name', header: 'Name', value: (s) => s.Spec.Name, width: 'minmax(160px, 1.4fr)' },
		{ id: 'image', header: 'Image', value: (s) => serviceImage(s.Spec), width: 'minmax(140px, 1.4fr)' },
		{ id: 'mode', header: 'Mode', value: (s) => serviceMode(s.Spec), width: '110px' },
		{ id: 'replicas', header: 'Replicas', value: (s) => replicas(s).running, format: (s) => replicas(s).text, width: '90px' },
		{ id: 'ports', header: 'Ports', value: servicePorts, width: 'minmax(110px, 1fr)' },
		{ id: 'stack', header: 'Stack', value: (s) => serviceStack(s.Spec), width: 'minmax(90px, 0.8fr)' },
		{ id: 'updated', header: 'Updated', value: (s) => s.UpdatedAt, format: (s) => age(s.UpdatedAt), width: '80px', align: 'end' },
		{ id: 'actions', header: 'Actions', value: () => '', sortable: false, filterable: false, width: '90px' }
	];

	async function remove(s: Service) {
		const stack = serviceStack(s.Spec);
		const ok = await confirmer.confirm({
			title: 'Delete service',
			message: `Delete ${s.Spec.Name}? All its tasks are stopped and removed.${stack ? ` It belongs to stack ${stack}: redeploying the stack creates it again.` : ''}`,
			confirmLabel: 'Delete',
			danger: true
		});
		if (!ok) return;
		busy = { ...busy, [s.ID]: true };
		const r = await api.removeService(s.ID);
		busy = { ...busy, [s.ID]: false };
		if (r.ok) toasts.success(`Service ${s.Spec.Name} deleted.`);
		void load();
	}
</script>

<svelte:head><title>Services · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Services</h1>
	<div class="btn-row">
		<LiveIndicator state={live} />
		<button class="btn" type="button" onclick={load}>Refresh</button>
		<a class="btn primary" href="/docker/services/new">Create service</a>
	</div>
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

<div class="fill">
	{#if loaded}
		<DataTable rows={visible} {columns} key={(s) => s.ID} label="Services" filterPlaceholder="Filter services…">
			{#snippet toolbar()}
				{#if stacks.length}
					<label class="sr-only" for="services-stack">Stack</label>
					<select id="services-stack" class="input" bind:value={stackFilter}>
						<option value="">All stacks</option>
						{#each stacks as st (st)}<option value={st}>{st}</option>{/each}
					</select>
				{/if}
			{/snippet}
			{#snippet cell(s, column)}
				{#if column.id === 'name'}
					<a href="/docker/services/{s.ID}">{s.Spec.Name}</a>
				{:else if column.id === 'replicas'}
					{@const r = replicas(s)}
					<Badge tone={r.tone}>{r.text}</Badge>
				{:else if column.id === 'updated'}
					<span title={dateTime(s.UpdatedAt)}>{age(s.UpdatedAt)}</span>
				{:else if column.id === 'actions'}
					<span class="row-actions">
						<a class="icon-btn" href="/docker/services/{s.ID}?tab=logs" title="Logs" aria-label="Logs of {s.Spec.Name}"><Icon path={ICONS.logs} size={15} /></a>
						<button class="icon-btn danger" type="button" title="Delete" aria-label="Delete {s.Spec.Name}" disabled={busy[s.ID]} onclick={() => remove(s)}><Icon path={ICONS.trash} size={15} /></button>
					</span>
				{:else}
					{column.format ? column.format(s) : String(column.value(s) ?? '')}
				{/if}
			{/snippet}
		</DataTable>
	{:else if !error}
		<p class="muted">Loading services…</p>
	{/if}
</div>

<style>
	.fill {
		flex: 1;
		min-height: 0;
	}
	a.btn.primary {
		text-decoration: none;
		color: var(--accent-fg);
	}
</style>
