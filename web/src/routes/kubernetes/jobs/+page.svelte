<script lang="ts">
	import { page } from '$app/state';
	import ResourceList from '#lib/components/ResourceList.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import Icon from '#lib/components/Icon.svelte';
	import WorkloadPods from '#lib/components/WorkloadPods.svelte';
	import { ICONS } from '#lib/components/icons.ts';
	import type { Column } from '#lib/components/table.ts';
	import { age, kube, yamlHref, type Job } from '#lib/api/kube.ts';
	import { completions, duration, jobFailure, jobOwner, jobPodSelector, jobSeconds, jobState, jobTone } from '#lib/kube-workloads.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	const env = envs.selectedId!;
	const api = kube(env);
	// `?cronjob=<name>&namespace=<ns>` lists the jobs of one cron job (its namespace wins
	// over the namespace selector).
	const cronJob = page.url.searchParams.get('cronjob') ?? '';
	const ns = cronJob ? (page.url.searchParams.get('namespace') ?? kubeNs.current) : kubeNs.current;
	let list = $state<ResourceList<Job> | null>(null);
	let target = $state<Job | null>(null);
	let podsOpen = $state(false);

	const load = async () => {
		const r = await api.jobs(ns);
		if (r.ok && cronJob && r.data) r.data.items = r.data.items.filter((j) => jobOwner(j) === cronJob);
		return r;
	};
	const ownerHref = (j: Job) =>
		`/kubernetes/jobs?cronjob=${encodeURIComponent(jobOwner(j) ?? '')}&namespace=${encodeURIComponent(j.metadata.namespace ?? '')}`;

	const columns: Column<Job>[] = [
		{ id: 'name', header: 'Name', value: (j) => j.metadata.name, width: 'minmax(200px, 2fr)' },
		{ id: 'namespace', header: 'Namespace', value: (j) => j.metadata.namespace ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'status', header: 'Status', value: jobState, width: '130px' },
		{ id: 'completions', header: 'Completions', value: completions, width: '100px', align: 'end' },
		{ id: 'pods', header: 'Active / failed', value: (j) => `${j.status?.active ?? 0} / ${j.status?.failed ?? 0}`, width: '110px', align: 'end' },
		{ id: 'duration', header: 'Duration', value: (j) => jobSeconds(j) ?? -1, format: (j) => duration(jobSeconds(j)), width: '90px', align: 'end' },
		{ id: 'owner', header: 'CronJob', value: (j) => jobOwner(j) ?? '', width: 'minmax(120px, 1fr)' },
		{ id: 'age', header: 'Age', value: (j) => j.metadata.creationTimestamp ?? '', format: (j) => age(j.metadata.creationTimestamp), width: '70px', align: 'end' },
		{ id: 'actions', header: '', value: () => '', sortable: false, filterable: false, width: '80px' }
	];

	function openPods(j: Job) {
		target = j;
		podsOpen = true;
	}

	async function remove(j: Job) {
		const ok = await confirmer.confirm({
			title: 'Delete job',
			message: `Delete job ${j.metadata.namespace}/${j.metadata.name} and its pods (and their logs)?`,
			confirmLabel: 'Delete',
			danger: true
		});
		if (!ok) return;
		const r = await api.deleteJob(j.metadata.namespace ?? 'default', j.metadata.name);
		if (r.ok) toasts.success(`Job ${j.metadata.name} deleted.`);
		void list?.reload();
	}
</script>

{#if cronJob}
	<p class="filter">
		Jobs of cron job <strong>{ns}/{cronJob}</strong> · <a href="/kubernetes/jobs">All jobs</a> · <a href="/kubernetes/cronjobs">CronJobs</a>
	</p>
{/if}

<ResourceList bind:this={list} title="Jobs" {load} {columns} key={(j) => j.metadata.uid} interval={5000}>
	{#snippet cell(j, column)}
		{#if column.id === 'name'}
			<a href={yamlHref('jobs', j.metadata)}>{j.metadata.name}</a>
		{:else if column.id === 'status'}
			<span title={jobFailure(j) ?? ''}><Badge tone={jobTone(jobState(j))}>{jobState(j)}</Badge></span>
		{:else if column.id === 'owner'}
			{#if jobOwner(j)}<a href={ownerHref(j)}>{jobOwner(j)}</a>{:else}<span class="muted">—</span>{/if}
		{:else if column.id === 'actions'}
			<span class="row-actions">
				<button class="icon-btn" type="button" title="Pods and logs" aria-label="Pods of {j.metadata.name}" onclick={() => openPods(j)}><Icon path={ICONS.logs} size={15} /></button>
				<button class="icon-btn danger" type="button" title="Delete" aria-label="Delete {j.metadata.name}" onclick={() => remove(j)}><Icon path={ICONS.trash} size={15} /></button>
			</span>
		{:else}
			{column.format ? column.format(j) : String(column.value(j) ?? '')}
		{/if}
	{/snippet}
</ResourceList>

{#if target}
	<WorkloadPods bind:open={podsOpen} {env} namespace={target.metadata.namespace ?? 'default'} selector={jobPodSelector(target)} title="Pods of {target.metadata.name}" />
{/if}

<style>
	.filter {
		margin: 0 0 8px;
	}
</style>
