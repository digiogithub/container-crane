<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import CodeEditor from '#lib/editor/CodeEditor.svelte';
	import YamlEditor from '#lib/editor/YamlEditor.svelte';
	import DryRun from '../../DryRun.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { charts, helm, helmRepositories, type HelmRelease, type HelmRevision } from '#lib/api/helm.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { toYaml } from '#lib/workers/yaml-client.ts';
	import { chartList, parseHelmTime, releaseStatusTone, repoOptions, splitChartRef, type RepoOption } from '#lib/helm.ts';
	import { dateTime } from '#lib/format.ts';

	const api = helm(envs.selectedId!);
	const namespace = $derived(page.params.ns ?? 'default');
	const name = $derived(page.params.name ?? '');

	type Tab = 'values' | 'manifest' | 'history' | 'upgrade';
	let tab = $state<Tab>('values');

	let release = $state<HelmRelease | null>(null);
	let current = $state<HelmRelease | null>(null);
	let viewing = $state<number | null>(null);
	let valuesText = $state('');
	let history = $state<HelmRevision[]>([]);
	let error = $state<ApiError | null>(null);
	let busy = $state<string | null>(null);

	// Upgrade form.
	let repos = $state<RepoOption[]>([]);
	let repo = $state('');
	let chart = $state('');
	let versions = $state<string[]>([]);
	let version = $state('');
	let values = $state('');
	let valuesValid = $state(true);
	let atomic = $state(true);
	let upgradeError = $state<string | null>(null);
	let dryOpen = $state(false);
	let dryResult = $state<HelmRelease | null>(null);

	const seconds = (t: string | undefined) => parseHelmTime(t) / 1000;

	/** Chart of the current revision: from the status (Helm 3) or the history row (Helm 4 omits it from the status). */
	const chartInfo = $derived.by(() => {
		const meta = current?.chart?.metadata;
		if (meta?.name) return { name: meta.name, version: meta.version ?? '', appVersion: meta.appVersion ?? '' };
		const row = history.find((h) => h.revision === current?.version);
		if (!row) return null;
		return { ...splitChartRef(row.chart), appVersion: row.app_version };
	});

	async function yamlOf(v: Record<string, unknown> | null | undefined): Promise<string> {
		if (!v || !Object.keys(v).length) return '';
		try {
			return await toYaml(v);
		} catch {
			return JSON.stringify(v, null, 2);
		}
	}

	async function load(revision: number | null = viewing) {
		const r = await api.release(name, namespace, revision ?? undefined);
		if (!r.ok) return void (error = r.error);
		error = null;
		release = r.data;
		viewing = revision;
		valuesText = await yamlOf(r.data?.values);
		if (revision == null) current = r.data;
	}

	async function loadHistory() {
		const r = await api.history(name, namespace);
		if (r.ok) history = [...(r.data ?? [])].sort((a, b) => b.revision - a.revision);
	}

	async function resetUpgrade() {
		chart = chartInfo?.name ?? '';
		version = chartInfo?.version ?? '';
		values = await yamlOf(current?.values);
		upgradeError = null;
	}

	async function loadRepos() {
		if (!session.user) return;
		const r = await helmRepositories.list(session.user.Id);
		if (!r.ok) return;
		repos = repoOptions(r.data);
		repo ||= repos[0]?.url ?? '';
	}

	// Versions of the chart in the chosen repository.
	$effect(() => {
		const url = repo;
		const c = chart.trim();
		if (!url || !c) return void (versions = []);
		const t = setTimeout(async () => {
			const r = await charts.index(url);
			if (url !== repo || c !== chart.trim()) return;
			versions = r.ok ? (chartList(r.data).find((x) => x.name === c)?.versions.map((v) => v.version) ?? []) : [];
		}, 300);
		return () => clearTimeout(t);
	});

	onMount(() => {
		void Promise.all([loadHistory(), load(null)]).then(resetUpgrade);
		void loadRepos();
	});

	function payload() {
		return { Name: name, Repo: repo, Chart: chart.trim(), Namespace: namespace, Values: values, Version: version.trim(), Atomic: atomic };
	}

	function upgradeProblem(): string | null {
		if (!repo) return 'Choose a repository. Add your own under Settings > Helm repositories.';
		if (!chart.trim()) return 'Give the chart name.';
		if (values.trim() && !valuesValid) return 'Fix the YAML errors in the values first.';
		return null;
	}

	async function dryRun() {
		upgradeError = upgradeProblem();
		if (upgradeError) return;
		busy = 'dry-run';
		const r = await api.install(payload(), true);
		busy = null;
		if (!r.ok) return void (upgradeError = r.error.text);
		dryResult = r.data;
		dryOpen = true;
	}

	async function upgrade() {
		upgradeError = upgradeProblem();
		if (upgradeError) return;
		busy = 'upgrade';
		const r = await api.install(payload());
		busy = null;
		if (!r.ok) return void (upgradeError = r.error.text);
		toasts.success(`Release ${name} upgraded (revision ${r.data?.version ?? '?'}).`);
		await Promise.all([loadHistory(), load(null)]);
		await resetUpgrade();
		tab = 'history';
	}

	async function rollback(rev: number) {
		const ok = await confirmer.confirm({
			title: 'Roll back release',
			message: `Roll back ${namespace}/${name} to revision ${rev}? Helm deploys that revision's chart and values as a new revision.`,
			confirmLabel: 'Roll back',
			danger: true
		});
		if (!ok) return;
		busy = `rollback-${rev}`;
		const r = await api.rollback(name, namespace, rev);
		busy = null;
		if (!r.ok) return;
		toasts.success(`Release ${name} rolled back to revision ${rev}.`);
		await Promise.all([loadHistory(), load(null)]);
		await resetUpgrade();
	}

	async function uninstall() {
		const ok = await confirmer.confirm({
			title: 'Uninstall release',
			message: `Uninstall ${namespace}/${name}? Every object the release created is deleted, and its history is removed.`,
			confirmLabel: 'Uninstall',
			danger: true
		});
		if (!ok) return;
		busy = 'uninstall';
		const r = await api.uninstall(name, namespace);
		busy = null;
		if (r.ok) {
			toasts.success(`Release ${name} uninstalled.`);
			void goto('/kubernetes/helm');
		}
	}
</script>

<svelte:head><title>{name} · Helm · container-crane</title></svelte:head>

<div class="page-header">
	<h1>
		<a class="crumb" href="/kubernetes/helm">Helm</a> / {namespace}/{name}
		{#if current?.info?.status}<Badge tone={releaseStatusTone(current.info.status)}>{current.info.status}</Badge>{/if}
	</h1>
	<div class="btn-row">
		<button class="btn" type="button" onclick={() => (load(viewing), loadHistory())}>Refresh</button>
		<button class="btn danger" type="button" disabled={!!busy || !current} onclick={uninstall}>{busy === 'uninstall' ? 'Uninstalling…' : 'Uninstall'}</button>
	</div>
</div>

{#if error}<ErrorState {error} onretry={() => load(viewing)} />{/if}

{#if current}
	<section class="card">
		<dl class="props">
			<dt>Chart</dt>
			<dd>{chartInfo ? `${chartInfo.name} ${chartInfo.version}` : 'unknown'}</dd>
			{#if chartInfo?.appVersion}<dt>App version</dt><dd>{chartInfo.appVersion}</dd>{/if}
			<dt>Revision</dt>
			<dd>{current.version}</dd>
			<dt>Namespace</dt>
			<dd>{current.namespace}</dd>
			{#if current.info?.first_deployed}<dt>First deployed</dt><dd>{dateTime(seconds(current.info.first_deployed))}</dd>{/if}
			{#if current.info?.last_deployed}<dt>Last deployed</dt><dd>{dateTime(seconds(current.info.last_deployed))}</dd>{/if}
			{#if current.info?.description}<dt>Description</dt><dd>{current.info.description}</dd>{/if}
		</dl>
		{#if current.info?.notes}
			<details>
				<summary>Notes</summary>
				<pre class="json">{current.info.notes}</pre>
			</details>
		{/if}
	</section>

	<div class="tabs" role="tablist" aria-label="Release">
		{#each [['values', 'Values'], ['manifest', 'Manifest'], ['history', 'History'], ['upgrade', 'Upgrade']] as [id, label] (id)}
			<button type="button" role="tab" aria-selected={tab === id} onclick={() => (tab = id as Tab)}>{label}</button>
		{/each}
	</div>

	<section class="card" role="tabpanel">
		{#if (tab === 'values' || tab === 'manifest') && viewing != null}
			<p class="viewing">
				Showing revision {viewing}.
				<button class="btn small" type="button" onclick={() => load(null)}>Back to the current revision</button>
			</p>
		{/if}
		{#if tab === 'values'}
			<p class="muted">Computed values (chart defaults merged with the values given at install or upgrade).</p>
			{#if valuesText}
				<CodeEditor value={valuesText} readonly label="Release values" height="420px" />
			{:else}
				<p class="muted">No values.</p>
			{/if}
		{:else if tab === 'manifest'}
			<CodeEditor value={release?.manifest ?? ''} readonly label="Release manifest" height="480px" />
		{:else if tab === 'history'}
			<table class="simple">
				<thead><tr><th>Revision</th><th>Updated</th><th>Status</th><th>Chart</th><th>App version</th><th>Description</th><th></th></tr></thead>
				<tbody>
					{#each history as h (h.revision)}
						<tr>
							<td>{h.revision}</td>
							<td>{dateTime(seconds(h.updated))}</td>
							<td><Badge tone={releaseStatusTone(h.status)}>{h.status}</Badge></td>
							<td class="mono">{h.chart}</td>
							<td>{h.app_version}</td>
							<td>{h.description}</td>
							<td class="btn-row">
								<button class="btn small" type="button" onclick={() => ((tab = 'manifest'), load(h.revision === current?.version ? null : h.revision))}>View</button>
								{#if h.revision !== current?.version}
									<button class="btn small" type="button" disabled={!!busy} onclick={() => rollback(h.revision)}>{busy === `rollback-${h.revision}` ? 'Rolling back…' : 'Roll back'}</button>
								{/if}
							</td>
						</tr>
					{:else}
						<tr><td colspan="7" class="muted">No history.</td></tr>
					{/each}
				</tbody>
			</table>
		{:else}
			<div class="form">
				<div class="grid">
					<label
						>Repository
						<select class="input" bind:value={repo}>
							{#each repos as r (r.url)}<option value={r.url}>{r.label}</option>{/each}
						</select>
					</label>
					<label>Chart <input class="input mono" bind:value={chart} /></label>
					<label
						>Version
						<input class="input mono" list="helm-upgrade-versions" bind:value={version} placeholder="latest" />
						<datalist id="helm-upgrade-versions">{#each versions as v (v)}<option value={v}></option>{/each}</datalist>
					</label>
				</div>
				{#if !repos.length}<p class="hint">No repository is available. An administrator sets the global one; you can add your own under <a href="/settings?tab=helm">Settings › Helm repositories</a>.</p>{/if}
				<div>
					<p class="label">Values (YAML)</p>
					<YamlEditor bind:value={values} bind:valid={valuesValid} label="Values for the upgrade" height="380px" />
					<p class="hint">Pre-filled with the current computed values; the upgrade uses exactly these values.</p>
				</div>
				<label class="inline"><input type="checkbox" bind:checked={atomic} /> Atomic (roll back automatically if the upgrade fails)</label>
				{#if upgradeError}<p class="form-error" role="alert">{upgradeError}</p>{/if}
				<div class="btn-row">
					<button class="btn" type="button" disabled={!!busy} onclick={dryRun}>{busy === 'dry-run' ? 'Rendering…' : 'Dry run'}</button>
					<button class="btn primary" type="button" disabled={!!busy} onclick={upgrade}>{busy === 'upgrade' ? 'Upgrading…' : 'Upgrade'}</button>
					<button class="btn" type="button" onclick={resetUpgrade}>Reset</button>
				</div>
			</div>
		{/if}
	</section>
{:else if !error}
	<p class="muted">Loading release…</p>
{/if}

<DryRun bind:open={dryOpen} result={dryResult} />

<style>
	h1 {
		display: flex;
		align-items: center;
		gap: 10px;
		flex-wrap: wrap;
	}
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
	section {
		margin-bottom: 16px;
	}
	details {
		margin-top: 12px;
	}
	pre.json {
		max-height: 260px;
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
		gap: 12px;
	}
	.label {
		margin: 0 0 6px;
		font-weight: 600;
		font-size: 13px;
	}
	.viewing {
		display: flex;
		align-items: center;
		gap: 10px;
		margin: 0 0 10px;
	}
</style>
