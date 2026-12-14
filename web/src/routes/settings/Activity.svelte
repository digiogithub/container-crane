<script lang="ts">
	import { onMount } from 'svelte';
	import DataTable from '#lib/components/DataTable.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import type { Column } from '#lib/components/table.ts';
	import { activity } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { ActivityEntry } from '#lib/api/types.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { dateTime } from '#lib/format.ts';
	import { mergeActivity } from './activity.ts';

	const PAGE = 200;
	let rows = $state<ActivityEntry[]>([]);
	let error = $state<ApiError | null>(null);
	let loading = $state(false);
	let done = $state(false);

	const envName = (id: number | null) => (id == null ? '' : (envs.list.find((e) => e.id === id)?.name ?? `#${id}`));

	async function more(reset = false) {
		loading = true;
		const before = reset ? undefined : rows.at(-1)?.id;
		const r = await activity.list(before, PAGE);
		loading = false;
		if (!r.ok) return void (error = r.error);
		error = null;
		const page = r.data ?? [];
		rows = reset ? page : mergeActivity(rows, page);
		done = page.length < PAGE;
	}

	onMount(() => void more(true));

	const columns: Column<ActivityEntry>[] = [
		{ id: 'ts', header: 'Time', value: (a) => a.ts, format: (a) => dateTime(a.ts), width: '170px' },
		{ id: 'user', header: 'User', value: (a) => a.username, width: '120px' },
		{ id: 'action', header: 'Action', value: (a) => a.action, width: 'minmax(180px, 1.2fr)' },
		{ id: 'target', header: 'Target', value: (a) => a.target, width: 'minmax(200px, 2fr)' },
		{ id: 'env', header: 'Environment', value: (a) => envName(a.environment_id), width: '120px' },
		{ id: 'result', header: 'Result', value: (a) => a.result, width: '90px' }
	];
</script>

<section class="activity">
	{#if error}<ErrorState {error} onretry={() => more(true)} />{/if}
	<div class="table">
		<DataTable {rows} {columns} key={(a) => a.id} label="Activity" filterPlaceholder="Filter activity…">
			{#snippet toolbar()}
				<button class="btn small" type="button" onclick={() => more(true)} disabled={loading}>Refresh</button>
				<button class="btn small" type="button" onclick={() => more()} disabled={loading || done}>{done ? 'All loaded' : loading ? 'Loading…' : 'Load older'}</button>
			{/snippet}
			{#snippet cell(a, column)}
				{#if column.id === 'result'}
					<span class:bad={!/^(ok|success|2\d\d)$/i.test(a.result)}>{a.result}</span>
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
	.bad {
		color: var(--danger);
	}
</style>
