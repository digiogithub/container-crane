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
	import { docker, type Volume } from '#lib/api/docker.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { watchDockerEvents, type LiveState } from '#lib/stores/docker-events.ts';
	import { age, dateTime } from '#lib/format.ts';

	const env = envs.selectedId!;
	const api = docker(env);

	let rows = $state<Volume[]>([]);
	let loaded = $state(false);
	let error = $state<ApiError | null>(null);
	let live = $state<LiveState>('connecting');
	let createOpen = $state(false);
	let name = $state('');
	let driver = $state('local');

	async function load() {
		const r = await api.volumes();
		if (r.ok) {
			rows = r.data?.Volumes ?? [];
			error = null;
		} else error = r.error;
		loaded = true;
	}

	onMount(() => {
		void load();
		return watchDockerEvents(env, ['volume'], () => void load(), (s) => (live = s));
	});

	const columns: Column<Volume>[] = [
		{ id: 'name', header: 'Name', value: (v) => v.Name, width: 'minmax(200px, 2fr)' },
		{ id: 'driver', header: 'Driver', value: (v) => v.Driver, width: '100px' },
		{ id: 'mount', header: 'Mount point', value: (v) => v.Mountpoint, width: 'minmax(200px, 2fr)' },
		{ id: 'created', header: 'Created', value: (v) => v.CreatedAt ?? '', format: (v) => age(v.CreatedAt), width: '90px', align: 'end' },
		{ id: 'actions', header: '', value: () => '', sortable: false, filterable: false, width: '60px' }
	];

	async function remove(v: Volume) {
		if (!(await confirmer.confirm({ title: 'Remove volume', message: `Remove volume ${v.Name}? Its data is deleted.`, confirmLabel: 'Remove', danger: true }))) return;
		const r = await api.removeVolume(v.Name);
		if (r.ok) toasts.success(`Volume ${v.Name} removed.`);
		void load();
	}

	async function create(e: SubmitEvent) {
		e.preventDefault();
		const r = await api.createVolume(name.trim(), driver.trim() || 'local');
		if (!r.ok) return;
		createOpen = false;
		toasts.success(`Volume ${r.data?.Name ?? name} created.`);
		void load();
	}
</script>

<svelte:head><title>Volumes · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Volumes</h1>
	<div class="btn-row">
		<LiveIndicator state={live} />
		<button class="btn" type="button" onclick={load}>Refresh</button>
		<button class="btn primary" type="button" onclick={() => ((name = ''), (driver = 'local'), (createOpen = true))}>Create volume</button>
	</div>
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

<div class="fill">
	{#if loaded}
		<DataTable {rows} {columns} key={(v) => v.Name} label="Volumes" filterPlaceholder="Filter volumes…">
			{#snippet cell(v, column)}
				{#if column.id === 'actions'}
					<button class="icon-btn danger" type="button" title="Remove" aria-label="Remove {v.Name}" onclick={() => remove(v)}><Icon path={ICONS.trash} size={15} /></button>
				{:else if column.id === 'created'}
					<span title={dateTime(v.CreatedAt)}>{age(v.CreatedAt)}</span>
				{:else}
					<span class:mono={column.id !== 'driver'}>{String(column.value(v) ?? '')}</span>
				{/if}
			{/snippet}
		</DataTable>
	{:else}
		<p class="muted">Loading volumes…</p>
	{/if}
</div>

<Modal bind:open={createOpen} title="Create volume">
	<form id="volume-form" class="form" onsubmit={create}>
		<label>Name <span class="hint">Empty for a generated name.</span><input class="input mono" bind:value={name} /></label>
		<label>Driver <input class="input" bind:value={driver} /></label>
	</form>
	{#snippet actions()}
		<button class="btn" type="button" onclick={() => (createOpen = false)}>Cancel</button>
		<button class="btn primary" type="submit" form="volume-form">Create</button>
	{/snippet}
</Modal>

<style>
	.fill {
		flex: 1;
		min-height: 0;
	}
</style>
