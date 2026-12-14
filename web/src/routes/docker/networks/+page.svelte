<script lang="ts">
	import { onMount } from 'svelte';
	import DataTable from '#lib/components/DataTable.svelte';
	import Icon from '#lib/components/Icon.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import LiveIndicator from '#lib/components/LiveIndicator.svelte';
	import { ICONS } from '#lib/components/icons.ts';
	import type { Column } from '#lib/components/table.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import { docker, type Network } from '#lib/api/docker.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { watchDockerEvents, type LiveState } from '#lib/stores/docker-events.ts';
	import { age, dateTime, shortId } from '#lib/format.ts';

	const BUILTIN = new Set(['bridge', 'host', 'none']);
	const env = envs.selectedId!;
	const api = docker(env);

	let rows = $state<Network[]>([]);
	let loaded = $state(false);
	let error = $state<ApiError | null>(null);
	let live = $state<LiveState>('connecting');
	let createOpen = $state(false);
	let name = $state('');
	let driver = $state('bridge');
	let subnet = $state('');

	async function load() {
		const r = await api.networks();
		if (r.ok) {
			rows = r.data ?? [];
			error = null;
		} else error = r.error;
		loaded = true;
	}

	onMount(() => {
		void load();
		return watchDockerEvents(env, ['network'], () => void load(), (s) => (live = s));
	});

	const subnets = (n: Network) => (n.IPAM?.Config ?? []).map((c) => c.Subnet).filter(Boolean).join(', ');

	const columns: Column<Network>[] = [
		{ id: 'name', header: 'Name', value: (n) => n.Name, width: 'minmax(180px, 2fr)' },
		{ id: 'id', header: 'ID', value: (n) => shortId(n.Id), width: '130px' },
		{ id: 'driver', header: 'Driver', value: (n) => n.Driver, width: '100px' },
		{ id: 'scope', header: 'Scope', value: (n) => n.Scope, width: '80px' },
		{ id: 'subnet', header: 'Subnet', value: subnets, width: 'minmax(140px, 1fr)' },
		{ id: 'created', header: 'Created', value: (n) => n.Created, format: (n) => age(n.Created), width: '90px', align: 'end' },
		{ id: 'actions', header: '', value: () => '', sortable: false, filterable: false, width: '60px' }
	];

	async function remove(n: Network) {
		if (!(await confirmer.confirm({ title: 'Remove network', message: `Remove network ${n.Name}?`, confirmLabel: 'Remove', danger: true }))) return;
		const r = await api.removeNetwork(n.Id);
		if (r.ok) toasts.success(`Network ${n.Name} removed.`);
		void load();
	}

	async function create(e: SubmitEvent) {
		e.preventDefault();
		const r = await api.createNetwork(name.trim(), driver.trim() || 'bridge', subnet.trim() || undefined);
		if (!r.ok) return;
		createOpen = false;
		toasts.success(`Network ${name.trim()} created.`);
		void load();
	}
</script>

<svelte:head><title>Networks · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Networks</h1>
	<div class="btn-row">
		<LiveIndicator state={live} />
		<button class="btn" type="button" onclick={load}>Refresh</button>
		<button class="btn primary" type="button" onclick={() => ((name = ''), (driver = 'bridge'), (subnet = ''), (createOpen = true))}>Create network</button>
	</div>
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

<div class="fill">
	{#if loaded}
		<DataTable {rows} {columns} key={(n) => n.Id} label="Networks" filterPlaceholder="Filter networks…">
			{#snippet cell(n, column)}
				{#if column.id === 'actions'}
					<button class="icon-btn danger" type="button" title={BUILTIN.has(n.Name) ? 'Built-in network' : 'Remove'} aria-label="Remove {n.Name}" disabled={BUILTIN.has(n.Name)} onclick={() => remove(n)}
						><Icon path={ICONS.trash} size={15} /></button
					>
				{:else if column.id === 'created'}
					<span title={dateTime(n.Created)}>{age(n.Created)}</span>
				{:else if column.id === 'id'}
					<span class="mono" title={n.Id}>{shortId(n.Id)}</span>
				{:else}
					{String(column.value(n) ?? '')}
				{/if}
			{/snippet}
		</DataTable>
	{:else}
		<p class="muted">Loading networks…</p>
	{/if}
</div>

<Modal bind:open={createOpen} title="Create network">
	<form id="network-form" class="form" onsubmit={create}>
		<label>Name <input class="input mono" required bind:value={name} /></label>
		<label>Driver <input class="input" bind:value={driver} /></label>
		<label>Subnet <span class="hint">Optional CIDR, e.g. 172.30.0.0/24.</span><input class="input mono" bind:value={subnet} /></label>
	</form>
	{#snippet actions()}
		<button class="btn" type="button" onclick={() => (createOpen = false)}>Cancel</button>
		<button class="btn primary" type="submit" form="network-form">Create</button>
	{/snippet}
</Modal>

<style>
	.fill {
		flex: 1;
		min-height: 0;
	}
</style>
