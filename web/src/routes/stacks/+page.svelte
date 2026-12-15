<script lang="ts">
	import { onMount } from 'svelte';
	import DataTable from '#lib/components/DataTable.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import type { Column } from '#lib/components/table.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { Stack } from '#lib/api/types.ts';
	import { stacks as stackApi, teams as teamApi, users as userApi } from '#lib/api/crane.ts';
	import { accessMode, ownershipLabel, ownershipTone, type Names } from '#lib/ownership.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { isSettling, stackKind, stackStatus } from '#lib/stacks.ts';
	import { age, dateTime } from '#lib/format.ts';

	let rows = $state<Stack[]>([]);
	let loaded = $state(false);
	let error = $state<ApiError | null>(null);
	let envFilter = $state<number | 'all'>('all');
	let names = $state<Names>({ users: new Map(), teams: new Map() });

	const envName = (id: number) => envs.list.find((e) => e.id === id)?.name ?? `#${id}`;
	const visible = $derived(envFilter === 'all' ? rows : rows.filter((s) => s.EndpointId === envFilter));

	async function load() {
		const r = await stackApi.list();
		if (r.ok) {
			rows = r.data ?? [];
			error = null;
		} else error = r.error;
		loaded = true;
	}

	async function loadNames() {
		const [u, t] = await Promise.all([userApi.list(), teamApi.list()]);
		names = {
			users: new Map(u.ok ? (u.data ?? []).map((x) => [x.Id, x.Username]) : []),
			teams: new Map(t.ok ? (t.data ?? []).map((x) => [x.Id, x.Name]) : [])
		};
	}

	onMount(() => {
		void load();
		void loadNames();
		// Poll faster while something is deploying.
		let t: ReturnType<typeof setTimeout>;
		const tick = () => {
			t = setTimeout(
				async () => {
					if (document.visibilityState === 'visible') await load();
					tick();
				},
				rows.some(isSettling) ? 2000 : 10_000
			);
		};
		tick();
		return () => clearTimeout(t);
	});

	const columns: Column<Stack>[] = [
		{ id: 'name', header: 'Name', value: (s) => s.Name, width: 'minmax(180px, 2fr)' },
		{ id: 'kind', header: 'Type', value: stackKind, width: '110px' },
		{ id: 'status', header: 'Status', value: (s) => stackStatus(s).label, width: '120px' },
		{ id: 'env', header: 'Environment', value: (s) => envName(s.EndpointId), width: 'minmax(120px, 1fr)' },
		{ id: 'namespace', header: 'Namespace', value: (s) => s.Namespace ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'updated', header: 'Updated', value: (s) => s.UpdateDate || s.CreationDate, format: (s) => age(s.UpdateDate || s.CreationDate), width: '90px', align: 'end' },
		{ id: 'by', header: 'By', value: (s) => s.UpdatedBy || s.CreatedBy, width: '110px' },
		{ id: 'ownership', header: 'Ownership', value: (s) => ownershipLabel(s.ResourceControl, names), width: 'minmax(120px, 1fr)' }
	];
</script>

<svelte:head><title>Stacks · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Stacks</h1>
	<div class="btn-row">
		<button class="btn" type="button" onclick={load}>Refresh</button>
		<a class="btn primary" href="/stacks/new">Add stack</a>
	</div>
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

<div class="fill">
	{#if loaded}
		<DataTable rows={visible} {columns} key={(s) => s.Id} label="Stacks" filterPlaceholder="Filter stacks…" emptyText={rows.length ? "No stacks in this environment." : "No stacks yet. Deploy one with “Add stack”."}>
			{#snippet toolbar()}
				<label class="sr-only" for="stacks-env">Environment</label>
				<select id="stacks-env" class="input" bind:value={envFilter}>
					<option value="all">All environments</option>
					{#each envs.list as e (e.id)}<option value={e.id}>{e.name}</option>{/each}
				</select>
			{/snippet}
			{#snippet cell(s, column)}
				{#if column.id === 'name'}
					<a href="/stacks/{s.Id}">{s.Name}</a>
				{:else if column.id === 'status'}
					{@const st = stackStatus(s)}
					<Badge tone={st.tone}>{st.label}</Badge>
				{:else if column.id === 'ownership'}
					<span title={ownershipLabel(s.ResourceControl, names)}><Badge tone={ownershipTone(accessMode(s.ResourceControl))}>{accessMode(s.ResourceControl)}</Badge></span>
				{:else if column.id === 'updated'}
					<span title={dateTime(s.UpdateDate || s.CreationDate)}>{age(s.UpdateDate || s.CreationDate)}</span>
				{:else}
					{String(column.value(s) ?? '')}
				{/if}
			{/snippet}
		</DataTable>
	{:else if !error}
		<p class="muted">Loading stacks…</p>
	{/if}
</div>

<style>
	.fill {
		flex: 1;
		min-height: 0;
	}
	a.btn {
		text-decoration: none;
	}
</style>
