<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import Icon from '#lib/components/Icon.svelte';
	import { ICONS } from '#lib/components/icons.ts';
	import type { Column } from '#lib/components/table.ts';
	import { age, kube, yamlHref, type CronJob, type Job } from '#lib/api/kube.ts';
	import { jobBody, jobFailure, jobState, jobTone, lastRun, manualJob } from '#lib/kube-workloads.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	const api = kube(envs.selectedId!);
	const ns = kubeNs.current;
	let list = $state<ResourceList<CronJob> | null>(null);
	let jobs = $state<Job[]>([]);
	let busy = $state<string | null>(null);

	async function load() {
		const [crons, js] = await Promise.all([api.cronJobs(ns), api.jobs(ns, { quiet: true })]);
		if (js.ok) jobs = js.data?.items ?? [];
		return crons;
	}

	const jobsHref = (c: CronJob) =>
		`/kubernetes/jobs?cronjob=${encodeURIComponent(c.metadata.name)}&namespace=${encodeURIComponent(c.metadata.namespace ?? '')}`;
	const suspended = (c: CronJob) => c.spec?.suspend === true;
	const last = (c: CronJob) => lastRun(c, jobs);
	const lastLabel = (c: CronJob) => {
		const j = last(c);
		return j ? jobState(j) : '';
	};

	const columns: Column<CronJob>[] = [
		{ id: 'name', header: 'Name', value: (c) => c.metadata.name, width: 'minmax(180px, 2fr)' },
		{ id: 'namespace', header: 'Namespace', value: (c) => c.metadata.namespace ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'schedule', header: 'Schedule', value: (c) => `${c.spec?.schedule ?? ''}${c.spec?.timeZone ? ` (${c.spec.timeZone})` : ''}`, width: 'minmax(120px, 1fr)' },
		{ id: 'state', header: 'State', value: (c) => (suspended(c) ? 'Suspended' : 'Active'), width: '100px' },
		{ id: 'active', header: 'Running', value: (c) => c.status?.active?.length ?? 0, width: '80px', align: 'end' },
		{ id: 'lastSchedule', header: 'Last run', value: (c) => c.status?.lastScheduleTime ?? '', format: (c) => age(c.status?.lastScheduleTime), width: '80px', align: 'end' },
		{ id: 'result', header: 'Last result', value: lastLabel, width: '120px' },
		{ id: 'age', header: 'Age', value: (c) => c.metadata.creationTimestamp ?? '', format: (c) => age(c.metadata.creationTimestamp), width: '70px', align: 'end' },
		{ id: 'actions', header: '', value: () => '', sortable: false, filterable: false, width: '110px' }
	];

	async function runNow(c: CronJob) {
		const ok = await confirmer.confirm({
			title: 'Run now',
			message: `Start a job from ${c.metadata.namespace}/${c.metadata.name} now, outside its schedule?`,
			confirmLabel: 'Run'
		});
		if (!ok) return;
		busy = c.metadata.uid;
		const job = manualJob(c);
		const r = await api.createJob(c.metadata.namespace ?? 'default', jobBody(job));
		busy = null;
		if (r.ok) toasts.success(`Job ${job.metadata.name} started.`);
		void list?.reload();
	}

	async function toggle(c: CronJob) {
		const suspend = !suspended(c);
		if (suspend) {
			const ok = await confirmer.confirm({
				title: 'Suspend cron job',
				message: `Suspend ${c.metadata.namespace}/${c.metadata.name}? No new jobs start until it is resumed; running jobs carry on.`,
				confirmLabel: 'Suspend'
			});
			if (!ok) return;
		}
		busy = c.metadata.uid;
		const r = await api.suspendCronJob(c.metadata.namespace ?? 'default', c.metadata.name, suspend);
		busy = null;
		if (r.ok) toasts.success(`${c.metadata.name} ${suspend ? 'suspended' : 'resumed'}.`);
		void list?.reload();
	}
</script>

<ResourceList bind:this={list} title="CronJobs" {load} {columns} key={(c) => c.metadata.uid} interval={10_000}>
	{#snippet cell(c, column)}
		{#if column.id === 'name'}
			<a href={yamlHref('cronjobs', c.metadata)}>{c.metadata.name}</a>
		{:else if column.id === 'schedule'}
			<span class="mono">{c.spec?.schedule ?? ''}</span>{#if c.spec?.timeZone}<span class="muted"> {c.spec.timeZone}</span>{/if}
		{:else if column.id === 'state'}
			<Badge tone={suspended(c) ? 'warn' : 'ok'}>{suspended(c) ? 'Suspended' : 'Active'}</Badge>
		{:else if column.id === 'result'}
			{@const j = last(c)}
			{#if j}
				<a href={jobsHref(c)} title={jobFailure(j) ?? j.metadata.name}><Badge tone={jobTone(jobState(j))}>{jobState(j)}</Badge></a>
			{:else}
				<span class="muted">—</span>
			{/if}
		{:else if column.id === 'actions'}
			<span class="row-actions">
				<button class="icon-btn" type="button" title="Run now" aria-label="Run {c.metadata.name} now" disabled={busy === c.metadata.uid} onclick={() => runNow(c)}
					><Icon path={ICONS.play} size={15} /></button
				>
				<button
					class="icon-btn"
					type="button"
					title={suspended(c) ? 'Resume' : 'Suspend'}
					aria-label="{suspended(c) ? 'Resume' : 'Suspend'} {c.metadata.name}"
					disabled={busy === c.metadata.uid}
					onclick={() => toggle(c)}><Icon path={suspended(c) ? ICONS.refresh : ICONS.pause} size={15} /></button
				>
				<a class="icon-btn" href={jobsHref(c)} title="Jobs" aria-label="Jobs of {c.metadata.name}"><Icon path={ICONS.logs} size={15} /></a>
			</span>
		{:else}
			{column.format ? column.format(c) : String(column.value(c) ?? '')}
		{/if}
	{/snippet}
</ResourceList>
