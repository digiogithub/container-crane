<script lang="ts">
	import { onMount } from 'svelte';
	import DataTable from '#lib/components/DataTable.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import type { Column } from '#lib/components/table.ts';
	import { activity, users } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { ActivityEntry } from '#lib/api/types.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { dateTime } from '#lib/format.ts';
	import { downloadResponse } from '#lib/download.ts';
	import { filenameFromDisposition } from '#lib/backup.ts';
	import LogFilterBar from './LogFilterBar.svelte';
	import { actionMethod, emptyFilters, exportFileName, isFailedResult, isMcpAction, logQuery, mergeActivity, queryKey } from './activity.ts';

	const PAGE = 200;
	const DEBOUNCE_MS = 300;
	let rows = $state<ActivityEntry[]>([]);
	let error = $state<ApiError | null>(null);
	let loading = $state(false);
	let exporting = $state(false);
	let done = $state(false);
	let filters = $state(emptyFilters());
	let knownUsers = $state<string[]>([]);
	/** Increases with every reload so late answers to an older filter are dropped. */
	let generation = 0;

	const query = $derived(logQuery(filters, 'activity'));
	const key = $derived(queryKey(query));
	const usernames = $derived([...new Set([...knownUsers, ...rows.map((r) => r.username)])].sort((a, b) => a.localeCompare(b)));

	const envName = (id: number | null) => (id == null ? '' : (envs.list.find((e) => e.id === id)?.name ?? `#${id}`));

	async function more(reset = false) {
		const gen = reset ? ++generation : generation;
		const q = query;
		loading = true;
		const before = reset ? undefined : rows.at(-1)?.id;
		const r = await activity.list(q, before, PAGE);
		if (gen !== generation) return;
		loading = false;
		if (!r.ok) return void (error = r.error);
		error = null;
		const page = r.data ?? [];
		rows = reset ? page : mergeActivity(rows, page);
		done = page.length < PAGE;
	}

	// Reload from the newest entry when the filters change (debounced for typing).
	let first = true;
	$effect(() => {
		void key;
		if (first) {
			first = false;
			void more(true);
			return;
		}
		const timer = setTimeout(() => void more(true), DEBOUNCE_MS);
		return () => clearTimeout(timer);
	});

	onMount(async () => {
		const r = await users.list();
		if (r.ok) knownUsers = (r.data ?? []).map((u) => u.Username);
	});

	async function exportCsv() {
		exporting = true;
		const f = filters;
		await downloadResponse(activity.export(query), (d) => exportFileName(filenameFromDisposition(d, 'activity.csv'), 'activity.csv', f, new Date()), 'Activity export');
		exporting = false;
	}

	const columns: Column<ActivityEntry>[] = [
		{ id: 'ts', header: 'Time', value: (a) => a.ts, format: (a) => dateTime(a.ts), width: '170px' },
		{ id: 'user', header: 'User', value: (a) => a.username, width: '120px' },
		{ id: 'action', header: 'Action', value: (a) => a.action, width: 'minmax(140px, 1fr)' },
		{ id: 'target', header: 'Target', value: (a) => a.target, width: 'minmax(200px, 2fr)' },
		{ id: 'env', header: 'Environment', value: (a) => envName(a.environment_id), width: '120px' },
		{ id: 'result', header: 'Result', value: (a) => a.result, width: '90px' }
	];
</script>

<section class="activity">
	<LogFilterBar
		bind:filters
		{usernames}
		environments={envs.list.map((e) => ({ id: e.id, name: e.name }))}
		searchPlaceholder="Search action, target or result…"
	/>
	{#if error}<ErrorState {error} onretry={() => more(true)} />{/if}
	<div class="table">
		<DataTable {rows} {columns} key={(a) => a.id} label="Activity" filterPlaceholder="Filter loaded rows…">
			{#snippet toolbar()}
				<button class="btn small" type="button" onclick={() => more(true)} disabled={loading}>Refresh</button>
				<button class="btn small" type="button" onclick={() => more()} disabled={loading || done}>{done ? 'All loaded' : loading ? 'Loading…' : 'Load older'}</button>
				<button class="btn small" type="button" onclick={exportCsv} disabled={exporting} title="Download every entry matching the filters as CSV"
					>{exporting ? 'Exporting…' : 'Export CSV'}</button
				>
			{/snippet}
			{#snippet cell(a, column)}
				{#if column.id === 'result'}
					{#if isFailedResult(a.result)}<Badge tone="danger">{a.result}</Badge>{:else}<span>{a.result}</span>{/if}
				{:else if column.id === 'action'}
					<span class="action"
						>{actionMethod(a.action)}{#if isMcpAction(a.action)}
							<span title="Made through the MCP server"><Badge tone="info">MCP</Badge></span>{/if}</span
					>
				{:else}
					<span title={column.id === 'target' ? a.target : undefined}>{column.format ? column.format(a) : String(column.value(a) ?? '')}</span>
				{/if}
			{/snippet}
		</DataTable>
	</div>
</section>

<style>
	.activity {
		display: flex;
		flex-direction: column;
		height: calc(100dvh - 220px);
		min-height: 360px;
		max-width: none !important;
	}
	.table {
		flex: 1;
		min-height: 0;
	}
	.action {
		display: inline-flex;
		align-items: center;
		gap: 6px;
	}
</style>
