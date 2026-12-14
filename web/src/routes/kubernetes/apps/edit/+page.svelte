<script lang="ts">
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import AppEditor from '../AppEditor.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { kube, type KubeList } from '#lib/api/kube.ts';
	import { APP_LABEL, WORKLOAD_KINDS, formFromLive, objectApiPath, type AppForm, type LiveApp, type LiveIngress, type LiveService, type LiveWorkload, type WorkloadKind } from '#lib/kube-app.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';

	const q = page.url.searchParams;
	const kind = (WORKLOAD_KINDS as string[]).includes(q.get('kind') ?? '') ? (q.get('kind') as WorkloadKind) : 'Deployment';
	const namespace = q.get('namespace') ?? '';
	const name = q.get('name') ?? '';
	const api = kube(envs.selectedId!);

	let initial = $state<AppForm | null>(null);
	let live = $state<LiveApp>({});
	let warnings = $state<string[]>([]);
	let error = $state<ApiError | null>(null);

	async function load() {
		error = null;
		const path = objectApiPath({ apiVersion: 'apps/v1', kind, metadata: { name, namespace } });
		const w = await api.get<LiveWorkload>(path);
		if (!w.ok) return void (error = w.error);
		const selector = { query: { labelSelector: `${APP_LABEL}=${name}` }, quiet: true };
		const ns = encodeURIComponent(namespace);
		const [svcs, ings] = await Promise.all([
			api.get<KubeList<LiveService>>(`/api/v1/namespaces/${ns}/services`, selector),
			api.get<KubeList<LiveIngress>>(`/apis/networking.k8s.io/v1/namespaces/${ns}/ingresses`, selector)
		]);
		const pick = <T extends { metadata: { name: string } }>(list: T[], what: string, extra: string[]): T | null => {
			if (list.length > 1) extra.push(`Several ${what}s carry the application label; the form edits ${list.find((x) => x.metadata.name === name)?.metadata.name ?? list[0]?.metadata.name}.`);
			return list.find((x) => x.metadata.name === name) ?? list[0] ?? null;
		};
		const extra: string[] = [];
		const service = svcs.ok ? pick(svcs.data.items, 'Service', extra) : null;
		const ingress = ings.ok ? pick(ings.data.items, 'Ingress', extra) : null;
		const loaded = formFromLive({ ...w.data, kind }, service, ingress);
		live = { service, ingress };
		warnings = [...loaded.warnings, ...extra];
		initial = loaded.form;
	}

	onMount(() => void load());
</script>

<svelte:head><title>Edit {name} · Kubernetes · container-crane</title></svelte:head>

<div class="page-header">
	<h1><a class="crumb" href="/kubernetes/deployments">Deployments</a> / Edit {kind} {namespace}/{name}</h1>
</div>

{#if error}
	<ErrorState {error} onretry={load} />
{:else if initial}
	<AppEditor {initial} editing {live} {warnings} />
{:else}
	<p class="muted">Loading…</p>
{/if}

<style>
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
</style>
