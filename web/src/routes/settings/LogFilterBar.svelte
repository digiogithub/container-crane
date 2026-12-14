<script lang="ts">
	import type { LogFilters } from './activity.ts';

	interface Props {
		filters: LogFilters;
		/** Usernames offered in the user select. */
		usernames: string[];
		/** Environments offered (activity only). */
		environments?: { id: number; name: string }[];
		/** Show the result select (sign-ins). */
		result?: boolean;
		/** Placeholder of the search box. */
		searchPlaceholder: string;
	}
	let { filters = $bindable(), usernames, environments, result = false, searchPlaceholder }: Props = $props();

	const uid = $props.id();
	const active = $derived(!!(filters.user || filters.environment || filters.from || filters.to || filters.search || filters.result !== 'all'));

	function reset() {
		filters = { user: '', environment: '', from: '', to: '', search: '', result: 'all' };
	}
</script>

<form class="filters" role="search" aria-label="Log filters" onsubmit={(e) => e.preventDefault()}>
	<label for="{uid}-user">User</label>
	<select id="{uid}-user" class="input" bind:value={filters.user}>
		<option value="">Everyone</option>
		{#each usernames as u (u)}<option value={u}>{u}</option>{/each}
	</select>
	{#if environments}
		<label for="{uid}-env">Environment</label>
		<select id="{uid}-env" class="input" bind:value={filters.environment}>
			<option value="">All</option>
			{#each environments as e (e.id)}<option value={String(e.id)}>{e.name}</option>{/each}
		</select>
	{/if}
	{#if result}
		<label for="{uid}-result">Result</label>
		<select id="{uid}-result" class="input" bind:value={filters.result}>
			<option value="all">All</option>
			<option value="success">Success</option>
			<option value="failure">Failure</option>
		</select>
	{/if}
	<label for="{uid}-from">From</label>
	<input id="{uid}-from" class="input" type="date" bind:value={filters.from} max={filters.to || undefined} />
	<label for="{uid}-to">To</label>
	<input id="{uid}-to" class="input" type="date" bind:value={filters.to} min={filters.from || undefined} />
	<input class="input search" type="search" aria-label="Search the server log" placeholder={searchPlaceholder} bind:value={filters.search} />
	<button class="btn small" type="button" onclick={reset} disabled={!active}>Clear filters</button>
</form>

<style>
	.filters {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px 8px;
		margin-bottom: 10px;
	}
	label {
		font-size: 12px;
		color: var(--fg-muted);
	}
	select,
	input {
		padding: 3px 8px;
		font-size: 13px;
	}
	.search {
		flex: 1 1 200px;
		min-width: 160px;
	}
</style>
