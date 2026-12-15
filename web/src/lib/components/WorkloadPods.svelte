<script lang="ts">
	import Modal from './Modal.svelte';
	import Badge from './Badge.svelte';
	import Icon from './Icon.svelte';
	import { ICONS } from './icons.ts';
	import { age, kube, podReady, podRestarts, podStatus, type Pod } from '#lib/api/kube.ts';

	/** Pods of one workload (a label selector in one namespace), with links to their page and logs. */
	interface Props {
		open: boolean;
		env: number;
		namespace: string;
		selector: string;
		title: string;
	}
	let { open = $bindable(), env, namespace, selector, title }: Props = $props();

	let pods = $state<Pod[]>([]);
	let loading = $state(false);
	let failed = $state(false);

	$effect(() => {
		if (!open || !selector) return;
		let live = true;
		loading = true;
		failed = false;
		void kube(env)
			.podsMatching(namespace, selector)
			.then((r) => {
				if (!live) return;
				loading = false;
				failed = !r.ok;
				pods = r.ok ? (r.data?.items ?? []).sort((a, b) => a.metadata.name.localeCompare(b.metadata.name)) : [];
			});
		return () => {
			live = false;
		};
	});

	const href = (p: Pod) => `/kubernetes/pods/${encodeURIComponent(p.metadata.namespace ?? namespace)}/${encodeURIComponent(p.metadata.name)}`;
	function tone(p: Pod): 'ok' | 'warn' | 'danger' | 'muted' {
		const s = podStatus(p);
		if (s === 'Running') return 'ok';
		if (s === 'Succeeded' || s === 'Completed') return 'muted';
		if (s === 'Pending' || s === 'ContainerCreating' || s === 'PodInitializing') return 'warn';
		return 'danger';
	}
</script>

<Modal bind:open {title} wide>
	{#if loading}
		<p class="muted">Loading pods…</p>
	{:else if failed}
		<p class="muted">The pods could not be loaded.</p>
	{:else if pods.length === 0}
		<p class="muted">No pods ({selector}).</p>
	{:else}
		<table class="pods">
			<thead><tr><th>Name</th><th>Ready</th><th>Status</th><th>Restarts</th><th>Node</th><th>Age</th><th></th></tr></thead>
			<tbody>
				{#each pods as p (p.metadata.uid)}
					<tr>
						<td><a href={href(p)}>{p.metadata.name}</a></td>
						<td>{podReady(p)}</td>
						<td><Badge tone={tone(p)}>{podStatus(p)}</Badge></td>
						<td>{podRestarts(p)}</td>
						<td>{p.spec?.nodeName ?? ''}</td>
						<td>{age(p.metadata.creationTimestamp)}</td>
						<td><a class="icon-btn" href="{href(p)}?tab=logs" title="Logs" aria-label="Logs of {p.metadata.name}"><Icon path={ICONS.logs} size={15} /></a></td>
					</tr>
				{/each}
			</tbody>
		</table>
	{/if}
</Modal>

<style>
	.pods {
		width: 100%;
		border-collapse: collapse;
		font-size: 13px;
	}
	.pods th,
	.pods td {
		text-align: left;
		padding: 6px 8px;
		border-bottom: 1px solid var(--border);
	}
	.pods th {
		font-weight: 600;
		color: var(--fg-muted);
	}
</style>
