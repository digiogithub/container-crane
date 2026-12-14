<script lang="ts">
	import { onMount } from 'svelte';
	import DataTable from '#lib/components/DataTable.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import type { Column } from '#lib/components/table.ts';
	import { authLog, users } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { AuthLogEntry } from '#lib/api/types.ts';
	import { dateTime } from '#lib/format.ts';
	import { downloadResponse } from '#lib/download.ts';
	import { filenameFromDisposition } from '#lib/backup.ts';
	import LogFilterBar from './LogFilterBar.svelte';
	import { emptyFilters, exportFileName, isFailedResult, logQuery, matchesResult, mergeActivity, queryKey } from './activity.ts';

	const PAGE = 200;
	const DEBOUNCE_MS = 300;
	let loaded = $state<AuthLogEntry[]>([]);
	let error = $state<ApiError | null>(null);
	let loading = $state(false);
	let exporting = $state(false);
	let done = $state(false);
	let filters = $state(emptyFilters());
	let knownUsers = $state<string[]>([]);
	let generation = 0;

	const query = $derived(logQuery(filters, 'auth'));
	const key = $derived(queryKey(query));
	// The server filters by result; the check here only guards rows loaded before a filter change.
	const rows = $derived(loaded.filter((r) => matchesResult(r.result, filters.result)));
	const usernames = $derived([...new Set([...knownUsers, ...loaded.map((r) => r.username).filter(Boolean)])].sort((a, b) => a.localeCompare(b)));

	async function more(reset = false) {
		const gen = reset ? ++generation : generation;
		const q = query;
		loading = true;
		const before = reset ? undefined : loaded.at(-1)?.id;
		const r = await authLog.list(q, before, PAGE);
		if (gen !== generation) return;
		loading = false;
		if (!r.ok) return void (error = r.error);
		error = null;
		const page = r.data ?? [];
		loaded = reset ? page : mergeActivity(loaded, page);
		done = page.length < PAGE;
	}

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
		await downloadResponse(authLog.export(query), (d) => exportFileName(filenameFromDisposition(d, 'auth-log.csv'), 'auth-log.csv', f, new Date()), 'Sign-in export');
		exporting = false;
	}

	const columns: Column<AuthLogEntry>[] = [
		{ id: 'ts', header: 'Time', value: (a) => a.ts, format: (a) => dateTime(a.ts), width: '170px' },
		{ id: 'user', header: 'User', value: (a) => a.username, width: '140px' },
		{ id: 'method', header: 'Method', value: (a) => a.method, width: '110px' },
		{ id: 'origin', header: 'Origin', value: (a) => a.origin, width: 'minmax(140px, 1fr)' },
		{ id: 'result', header: 'Result', value: (a) => a.result, width: '100px' },
		{ id: 'reason', header: 'Reason', value: (a) => a.reason, width: 'minmax(180px, 2fr)' }
	];
</script>

<section class="signins">
	<LogFilterBar bind:filters {usernames} result searchPlaceholder="Search user, origin, method or reason…" />
	{#if error}<ErrorState {error} onretry={() => more(true)} />{/if}
	<div class="table">
		<DataTable {rows} {columns} key={(a) => a.id} label="Sign-ins" filterPlaceholder="Filter loaded rows…">
			{#snippet toolbar()}
				<button class="btn small" type="button" onclick={() => more(true)} disabled={loading}>Refresh</button>
				<button class="btn small" type="button" onclick={() => more()} disabled={loading || done}>{done ? 'All loaded' : loading ? 'Loading…' : 'Load older'}</button>
				<button class="btn small" type="button" onclick={exportCsv} disabled={exporting} title="Download every sign-in matching the filters as CSV"
					>{exporting ? 'Exporting…' : 'Export CSV'}</button
				>
			{/snippet}
			{#snippet cell(a, column)}
				{#if column.id === 'result'}
					<Badge tone={isFailedResult(a.result) ? 'danger' : 'ok'}>{a.result}</Badge>
				{:else}
					<span class:bad={column.id === 'reason' && isFailedResult(a.result)} title={column.id === 'reason' || column.id === 'origin' ? String(column.value(a) ?? '') : undefined}
						>{column.format ? column.format(a) : String(column.value(a) ?? '')}</span
					>
				{/if}
			{/snippet}
		</DataTable>
	</div>
</section>

<style>
	.signins {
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
	.bad {
		color: var(--danger);
	}
</style>
