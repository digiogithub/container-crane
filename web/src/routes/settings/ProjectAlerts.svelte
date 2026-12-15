<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { managedProjects, projectChannels, type ManagedProject } from '#lib/api/notifications.ts';
	import { PROJECT_KINDS } from '#lib/notification-center.ts';
	import NotificationChannels from './NotificationChannels.svelte';

	let projects = $state<ManagedProject[] | null>(null);
	let error = $state<ApiError | null>(null);
	let selected = $state<number | null>(null);
	const current = $derived(projects?.find((p) => p.id === selected) ?? null);

	async function load() {
		const r = await managedProjects();
		if (!r.ok) return void (error = r.error);
		error = null;
		projects = r.data ?? [];
		if (!projects.some((p) => p.id === selected)) selected = projects[0]?.id ?? null;
	}

	onMount(() => void load());
</script>

{#if error}<ErrorState {error} onretry={load} />{/if}

{#if projects && projects.length === 0}
	<section class="card">
		<h2>Project alerts</h2>
		<p class="muted">Leaders of a team with access to a project can send its alerts to their own chat here. You do not lead such a team.</p>
	</section>
{:else if projects}
	{#if projects.length > 1}
		<div class="field">
			<label for="alert-project">Project</label>
			<select id="alert-project" class="input" bind:value={selected}>
				{#each projects as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
			</select>
		</div>
	{/if}
	{#if current}
		{#key current.id}
			<NotificationChannels api={projectChannels(current.id)} title="{current.name}: alert channels" kinds={PROJECT_KINDS} urlHint="A public webhook (Google Chat, Slack, Discord or your own). It may contain a token: it is stored encrypted.">
				{#snippet intro()}
					<p class="muted">
						Your team's own channels for <strong>{current.name}</strong>, on top of the global ones the administrators manage: workloads that stay degraded or recover, failed jobs of its cron jobs, and its environment going down. Each event goes to every channel that accepts it. You receive the events of the namespaces your team reaches: <span class="mono">{current.namespaces.join(', ')}</span>.
					</p>
				{/snippet}
			</NotificationChannels>
		{/key}
	{/if}
{/if}
