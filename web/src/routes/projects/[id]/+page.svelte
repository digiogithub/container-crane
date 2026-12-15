<script lang="ts">
	import { page } from '$app/state';
	import DataTable from '#lib/components/DataTable.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import Icon from '#lib/components/Icon.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import { ICONS } from '#lib/components/icons.ts';
	import type { Column } from '#lib/components/table.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { Project } from '#lib/api/types.ts';
	import { projects as projectApi } from '#lib/api/crane.ts';
	import { age, kube, podReady, podRestarts, podStatus, type Ingress, type KubeEvent, type ObjectMeta, type Pod, type Service } from '#lib/api/kube.ts';
	import { coversEvent, coversIngress, coversPod, coversWorkload, type WorkloadRef } from '#lib/project-scope.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { poll } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { session } from '#lib/stores/session.svelte.ts';

	type Workload = WorkloadRef & { uid: string; ready: number; desired: number; created?: string; schedule?: string; lastRun?: string };

	const id = $derived(Number(page.params.id));
	let project = $state<Project | null>(null);
	let error = $state<ApiError | null>(null);
	let workloads = $state<Workload[]>([]);
	let pods = $state<Pod[]>([]);
	let warnings = $state<KubeEvent[]>([]);
	let hosts = $state<string[]>([]);
	let partial = $state<string[]>([]);

	$effect(() => {
		const pid = id;
		project = null;
		error = null;
		void projectApi.get(pid).then((r) => {
			if (pid !== id) return;
			if (r.ok && r.data) {
				project = r.data;
				// Pod pages and the shell act on the selected environment.
				if (envs.selectedId !== r.data.environment_id) envs.select(r.data.environment_id);
			} else if (!r.ok) error = r.error;
		});
	});

	async function refresh(p: Project) {
		const api = kube(p.environment_id);
		const o = { quiet: true };
		const results = await Promise.all(
			p.namespaces.map(async (ns) => {
				const [d, s, ds, cj, po, ev, ing, svc] = await Promise.all([
					api.deployments(ns, o),
					api.statefulSets(ns, o),
					api.daemonSets(ns, o),
					api.cronJobs(ns, o),
					api.pods(ns, o),
					api.events(ns, o),
					api.ingresses(ns, o),
					api.services(ns, o)
				]);
				return { ns, d, s, ds, cj, po, ev, ing, svc };
			})
		);
		if (project?.id !== p.id) return;
		const items = <T,>(r: { ok: boolean; data?: { items?: T[] } | null }): T[] => (r.ok ? (r.data?.items ?? []) : []);
		const labels = (spec?: { selector?: { matchLabels?: Record<string, string> }; template?: { metadata?: { labels?: Record<string, string> } } }) =>
			spec?.template?.metadata?.labels ?? spec?.selector?.matchLabels ?? {};
		const base = (kind: Workload['kind'], m: ObjectMeta) => ({ kind, namespace: m.namespace ?? '', name: m.name, uid: m.uid ?? m.name, created: m.creationTimestamp });
		const all: Workload[] = [];
		const ps: Pod[] = [];
		const evs: KubeEvent[] = [];
		const ingresses: Ingress[] = [];
		const services: Service[] = [];
		const failed: string[] = [];
		for (const r of results) {
			if (!r.d.ok || !r.po.ok) failed.push(r.ns);
			for (const d of items(r.d)) all.push({ ...base('deployment', d.metadata), podLabels: labels(d.spec), ready: d.status?.readyReplicas ?? 0, desired: d.spec?.replicas ?? 0 });
			for (const x of items(r.s)) all.push({ ...base('statefulset', x.metadata), podLabels: labels(x.spec), ready: x.status?.readyReplicas ?? 0, desired: x.spec?.replicas ?? 0 });
			for (const x of items(r.ds)) all.push({ ...base('daemonset', x.metadata), podLabels: labels(x.spec), ready: x.status?.numberReady ?? 0, desired: x.status?.desiredNumberScheduled ?? 0 });
			for (const x of items(r.cj))
				all.push({ ...base('cronjob', x.metadata), podLabels: {}, ready: 0, desired: 0, schedule: x.spec?.suspend ? 'suspended' : x.spec?.schedule, lastRun: x.status?.lastScheduleTime });
			ps.push(...items(r.po));
			evs.push(...items(r.ev).filter((e) => e.type === 'Warning'));
			ingresses.push(...items(r.ing));
			services.push(...items(r.svc));
		}
		const covered = all.filter((w) => coversWorkload(p, w));
		const podsIn = ps.filter((x) => coversPod(p, x, all));
		const hs = new Set<string>();
		for (const i of ingresses.filter((i) => coversIngress(p, i, services, all))) {
			const tls = new Set((i.spec?.tls ?? []).flatMap((t) => t.hosts ?? []));
			for (const rule of i.spec?.rules ?? []) if (rule.host) hs.add(`${tls.has(rule.host) ? 'https' : 'http'}://${rule.host}`);
		}
		const when = (e: KubeEvent) => e.lastTimestamp ?? e.eventTime ?? e.metadata.creationTimestamp ?? '';
		workloads = covered;
		pods = podsIn;
		warnings = evs
			.filter((e) => coversEvent(p, e, all, podsIn))
			.sort((a, b) => when(b).localeCompare(when(a)))
			.slice(0, 20);
		hosts = [...hs].sort();
		partial = failed;
	}

	$effect(() => {
		const p = project;
		if (!p) return;
		return poll(() => void refresh(p), 5000);
	});

	const KIND_LABEL: Record<Workload['kind'], string> = { deployment: 'Deployment', statefulset: 'StatefulSet', daemonset: 'DaemonSet', cronjob: 'CronJob' };
	const workloadYaml = (w: Workload) => {
		const group = w.kind === 'cronjob' ? '/apis/batch/v1' : '/apis/apps/v1';
		return `/kubernetes/yaml?path=${encodeURIComponent(`${group}/namespaces/${encodeURIComponent(w.namespace)}/${w.kind}s/${encodeURIComponent(w.name)}`)}`;
	};
	const podHref = (p: Pod, tab?: string) =>
		`/kubernetes/pods/${encodeURIComponent(p.metadata.namespace ?? '')}/${encodeURIComponent(p.metadata.name)}${tab ? `?tab=${tab}` : ''}`;
	function podTone(p: Pod): 'ok' | 'warn' | 'danger' | 'muted' {
		const s = podStatus(p);
		if (s === 'Running') return 'ok';
		if (s === 'Succeeded' || s === 'Completed') return 'muted';
		if (s === 'Pending' || s === 'ContainerCreating' || s === 'PodInitializing') return 'warn';
		return 'danger';
	}

	async function restart(w: Workload) {
		if (!project) return;
		if (w.kind === 'cronjob') return;
		const ok = await confirmer.confirm({
			title: 'Restart',
			message: `Restart ${w.namespace}/${w.name}? Its pods are replaced one by one (rolling restart).`,
			confirmLabel: 'Restart'
		});
		if (!ok) return;
		const r = await kube(project.environment_id).restart(`${w.kind}s`, w.namespace, w.name);
		if (r.ok) toasts.success(`Restarting ${w.name}.`);
		void refresh(project);
	}

	async function removePod(p: Pod) {
		if (!project) return;
		const ok = await confirmer.confirm({
			title: 'Delete pod',
			message: `Delete pod ${p.metadata.namespace}/${p.metadata.name}? A controller (Deployment, StatefulSet…) will recreate it.`,
			confirmLabel: 'Delete',
			danger: true
		});
		if (!ok) return;
		const r = await kube(project.environment_id).deletePod(p.metadata.namespace ?? 'default', p.metadata.name);
		if (r.ok) toasts.success(`Pod ${p.metadata.name} deleted.`);
		void refresh(project);
	}

	const workloadColumns: Column<Workload>[] = [
		{ id: 'name', header: 'Name', value: (w) => w.name, width: 'minmax(180px, 2fr)' },
		{ id: 'kind', header: 'Kind', value: (w) => KIND_LABEL[w.kind], width: '110px' },
		{ id: 'namespace', header: 'Namespace', value: (w) => w.namespace, width: 'minmax(100px, 1fr)' },
		{ id: 'ready', header: 'Ready', value: (w) => (w.kind === 'cronjob' ? (w.schedule ?? '') : `${w.ready}/${w.desired}`), width: '130px' },
		{ id: 'age', header: 'Age', value: (w) => w.created ?? '', format: (w) => age(w.created), width: '70px', align: 'end' },
		{ id: 'actions', header: '', value: () => '', sortable: false, filterable: false, width: '60px' }
	];
	const podColumns: Column<Pod>[] = [
		{ id: 'name', header: 'Name', value: (p) => p.metadata.name, width: 'minmax(200px, 2fr)' },
		{ id: 'namespace', header: 'Namespace', value: (p) => p.metadata.namespace ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'ready', header: 'Ready', value: podReady, width: '70px' },
		{ id: 'status', header: 'Status', value: podStatus, width: '150px' },
		{ id: 'restarts', header: 'Restarts', value: podRestarts, width: '80px', align: 'end' },
		{ id: 'age', header: 'Age', value: (p) => p.metadata.creationTimestamp ?? '', format: (p) => age(p.metadata.creationTimestamp), width: '70px', align: 'end' },
		{ id: 'actions', header: '', value: () => '', sortable: false, filterable: false, width: '110px' }
	];
	const envName = $derived(project ? (envs.list.find((e) => e.id === project!.environment_id)?.name ?? `#${project.environment_id}`) : '');
</script>

<svelte:head><title>{project?.name ?? 'Project'} · container-crane</title></svelte:head>

{#if error}
	<ErrorState {error} />
{:else if !project}
	<p class="muted">Loading…</p>
{:else}
	<div class="page-header">
		<div>
			<h1>{project.name}</h1>
			{#if project.description}<p class="muted">{project.description}</p>{/if}
			<p class="meta muted">
				{envName} ·
				{#each project.namespaces as ns (ns)}<Badge tone="muted">{ns}</Badge>{' '}{/each}
			</p>
		</div>
		<div class="btn-row">
			{#if session.isAdmin}<a class="btn" href="/settings?tab=projects">Edit</a>{/if}
			<button class="btn" type="button" onclick={() => project && refresh(project)}>Refresh</button>
		</div>
	</div>

	{#if project.links.length || hosts.length}
		<section class="links">
			{#each project.links as l (l.url)}<a class="btn small" href={l.url} target="_blank" rel="noopener noreferrer">{l.label}</a>{/each}
			{#each hosts as h (h)}<a class="btn small" href={h} target="_blank" rel="noopener noreferrer">{h.replace(/^https?:\/\//, '')}</a>{/each}
		</section>
	{/if}

	{#if partial.length}
		<p class="warn">Could not read namespace{partial.length > 1 ? 's' : ''} {partial.join(', ')}.</p>
	{/if}

	<section>
		<h2>Workloads</h2>
		<div class="table">
			<DataTable rows={workloads} columns={workloadColumns} key={(w) => w.uid} label="Workloads" filterPlaceholder="Filter workloads…" emptyText="No workloads.">
				{#snippet cell(w, column)}
					{#if column.id === 'name'}
						<a href={workloadYaml(w)}>{w.name}</a>
					{:else if column.id === 'ready'}
						{#if w.kind === 'cronjob'}
							<span class="muted" title={w.lastRun ? `Last run ${w.lastRun}` : 'Never run'}>{w.schedule}{w.lastRun ? ` · ${age(w.lastRun)} ago` : ''}</span>
						{:else}
							<Badge tone={w.ready >= w.desired ? (w.desired === 0 ? 'muted' : 'ok') : 'warn'}>{w.ready}/{w.desired}</Badge>
						{/if}
					{:else if column.id === 'actions'}
						{#if w.kind !== 'cronjob'}
							<button class="icon-btn" type="button" title="Restart" aria-label="Restart {w.name}" onclick={() => restart(w)}><Icon path={ICONS.restart} size={15} /></button>
						{/if}
					{:else}
						{column.format ? column.format(w) : String(column.value(w) ?? '')}
					{/if}
				{/snippet}
			</DataTable>
		</div>
	</section>

	<section>
		<h2>Pods</h2>
		<div class="table">
			<DataTable rows={pods} columns={podColumns} key={(p) => p.metadata.uid ?? p.metadata.name} label="Pods" filterPlaceholder="Filter pods…" emptyText="No pods.">
				{#snippet cell(p, column)}
					{#if column.id === 'name'}
						<a href={podHref(p)}>{p.metadata.name}</a>
					{:else if column.id === 'status'}
						<Badge tone={podTone(p)}>{podStatus(p)}</Badge>
					{:else if column.id === 'actions'}
						<a class="icon-btn" href={podHref(p, 'logs')} title="Logs" aria-label="Logs of {p.metadata.name}"><Icon path={ICONS.logs} size={15} /></a>
						<a class="icon-btn" href={podHref(p, 'console')} title="Console" aria-label="Console of {p.metadata.name}"><Icon path={ICONS.terminal} size={15} /></a>
						<button class="icon-btn" type="button" title="Delete" aria-label="Delete {p.metadata.name}" onclick={() => removePod(p)}><Icon path={ICONS.trash} size={15} /></button>
					{:else}
						{column.format ? column.format(p) : String(column.value(p) ?? '')}
					{/if}
				{/snippet}
			</DataTable>
		</div>
	</section>

	<section>
		<h2>Recent warnings</h2>
		{#if warnings.length === 0}
			<p class="muted">No warning events.</p>
		{:else}
			<ul class="events">
				{#each warnings as e (e.metadata.uid ?? e.metadata.name)}
					<li>
						<span class="muted">{age(e.lastTimestamp ?? e.eventTime ?? e.metadata.creationTimestamp)}</span>
						<strong>{e.involvedObject?.kind}/{e.involvedObject?.name}</strong>
						<span>{e.reason}: {e.message}</span>
					</li>
				{/each}
			</ul>
		{/if}
	</section>
{/if}

<style>
	.meta {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 4px;
		margin: 4px 0 0;
	}
	.links {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		margin-bottom: 16px;
	}
	section {
		margin-bottom: 24px;
	}
	h2 {
		font-size: 1rem;
		margin: 0 0 8px;
	}
	.table {
		height: 320px;
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		grid-template-rows: minmax(0, 1fr);
	}
	.warn {
		color: var(--warn, #b45309);
	}
	.events {
		list-style: none;
		padding: 0;
		margin: 0;
		display: grid;
		gap: 6px;
		font-size: 0.875rem;
	}
	.events li {
		display: flex;
		gap: 8px;
		flex-wrap: wrap;
	}
</style>
