<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import YamlEditor from '#lib/editor/YamlEditor.svelte';
	import DryRun from '../DryRun.svelte';
	import { charts, helm, helmRepositories, type HelmRelease } from '#lib/api/helm.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { chartList, defaultReleaseName, filterCharts, releaseNameProblem, repoOptions, type ChartSummary, type RepoOption } from '#lib/helm.ts';

	const api = helm(envs.selectedId!);

	let repos = $state<RepoOption[]>([]);
	let reposLoaded = $state(false);
	let repo = $state('');
	let list = $state<ChartSummary[]>([]);
	let indexError = $state<string | null>(null);
	let loadingIndex = $state(false);
	let query = $state('');
	const shown = $derived(filterCharts(list, query));

	let chart = $state<ChartSummary | null>(null);
	let version = $state('');
	let defaults = $state('');
	let readme = $state('');
	let infoError = $state<string | null>(null);
	let loadingInfo = $state(false);
	let showReadme = $state(false);

	let name = $state('');
	let namespace = $state(kubeNs.current || 'default');
	let values = $state('');
	let valuesValid = $state(true);
	let atomic = $state(true);
	let error = $state<string | null>(null);
	let busy = $state<string | null>(null);
	let dryOpen = $state(false);
	let dryResult = $state<HelmRelease | null>(null);

	onMount(async () => {
		if (!session.user) return;
		const r = await helmRepositories.list(session.user.Id);
		reposLoaded = true;
		if (!r.ok) return;
		repos = repoOptions(r.data);
		repo = repos[0]?.url ?? '';
	});

	// The chart index of the chosen repository.
	$effect(() => {
		const url = repo;
		chart = null;
		list = [];
		indexError = null;
		if (!url) return;
		loadingIndex = true;
		void charts.index(url).then((r) => {
			if (url !== repo) return;
			loadingIndex = false;
			if (r.ok) list = chartList(r.data);
			else indexError = r.error.text;
		});
	});

	// Default values and readme of the chosen chart version.
	let infoSeq = 0;
	$effect(() => {
		const chartName = chart?.name;
		const v = version;
		const url = repo;
		if (!chartName || !v) return;
		const mine = ++infoSeq;
		loadingInfo = true;
		infoError = null;
		void Promise.all([charts.info('values', url, chartName, v), charts.info('readme', url, chartName, v)]).then(([vals, rd]) => {
			if (mine !== infoSeq) return;
			loadingInfo = false;
			if (vals.ok) values = defaults = vals.data;
			else infoError = `Could not read the chart's default values: ${vals.error.text}`;
			readme = rd.ok ? rd.data : '';
		});
	});

	function pick(c: ChartSummary) {
		chart = c;
		version = c.latest.version;
		name = defaultReleaseName(c.name);
		values = defaults = readme = '';
		error = null;
		showReadme = false;
	}

	function payload() {
		return { Name: name.trim(), Repo: repo, Chart: chart?.name ?? '', Namespace: namespace.trim() || 'default', Values: values, Version: version, Atomic: atomic };
	}

	function problem(): string | null {
		if (!chart) return 'Choose a chart.';
		const p = releaseNameProblem(name.trim());
		if (p) return p;
		if (values.trim() && !valuesValid) return 'Fix the YAML errors in the values first.';
		return null;
	}

	async function dryRun() {
		error = problem();
		if (error) return;
		busy = 'dry-run';
		const r = await api.install(payload(), true);
		busy = null;
		if (!r.ok) return void (error = r.error.text);
		dryResult = r.data;
		dryOpen = true;
	}

	async function install(e: SubmitEvent) {
		e.preventDefault();
		error = problem();
		if (error) return;
		busy = 'install';
		const p = payload();
		const r = await api.install(p);
		busy = null;
		if (!r.ok) return void (error = r.error.text);
		toasts.success(`Release ${p.Name} installed in ${p.Namespace}.`);
		void goto(`/kubernetes/helm/${encodeURIComponent(p.Namespace)}/${encodeURIComponent(p.Name)}`);
	}
</script>

<svelte:head><title>Install a chart · Helm · container-crane</title></svelte:head>

<div class="page-header">
	<h1><a class="crumb" href="/kubernetes/helm">Helm</a> / Install a chart</h1>
</div>

<section class="card">
	<div class="repo">
		<label for="helm-repo" class="label">Repository</label>
		<select id="helm-repo" class="input" bind:value={repo} disabled={!repos.length}>
			{#each repos as r (r.url)}<option value={r.url}>{r.label}</option>{/each}
		</select>
		<a class="small" href="/settings?tab=helm">Manage my repositories</a>
	</div>
	{#if reposLoaded && !repos.length}
		<p class="muted">
			No Helm repository is available. An administrator can set the global repository under Settings › Instance, and you can add your own under
			<a href="/settings?tab=helm">Settings › Helm repositories</a>.
		</p>
	{/if}
	{#if indexError}<p class="form-error" role="alert">{indexError}</p>{/if}
	{#if repo && !indexError}
		<input class="input search" type="search" placeholder="Search charts…" aria-label="Search charts" bind:value={query} data-filter-input />
		{#if loadingIndex}
			<p class="muted">Loading the repository index…</p>
		{:else}
			<ul class="charts" aria-label="Charts">
				{#each shown as c (c.name)}
					<li>
						<button type="button" class="chart" class:selected={chart?.name === c.name} aria-pressed={chart?.name === c.name} onclick={() => pick(c)}>
							{#if /^https?:\/\//.test(c.latest.icon ?? '')}<img src={c.latest.icon} alt="" width="28" height="28" loading="lazy" referrerpolicy="no-referrer" />{:else}<span class="ph" aria-hidden="true">{c.name[0]?.toUpperCase()}</span>{/if}
							<span class="text">
								<strong>{c.name}</strong> <span class="muted small">{c.latest.version}{c.latest.appVersion ? ` · app ${c.latest.appVersion}` : ''}</span>
								{#if c.latest.deprecated}<span class="dep">deprecated</span>{/if}
								<span class="desc muted">{c.latest.description ?? ''}</span>
							</span>
						</button>
					</li>
				{:else}
					<li class="muted">No chart matches.</li>
				{/each}
			</ul>
		{/if}
	{/if}
</section>

{#if chart}
	<form class="form card" onsubmit={install}>
		<h2>{chart.name}</h2>
		<div class="grid">
			<label
				>Version
				<select class="input" bind:value={version}>
					{#each chart.versions as v (v.version)}<option value={v.version}>{v.version}{v.appVersion ? ` (app ${v.appVersion})` : ''}</option>{/each}
				</select>
			</label>
			<label>Release name <input class="input mono" required bind:value={name} /></label>
			<label
				>Namespace
				<input class="input mono" list="helm-namespaces" bind:value={namespace} />
				<datalist id="helm-namespaces">{#each kubeNs.names as ns (ns)}<option value={ns}></option>{/each}</datalist>
			</label>
		</div>
		{#if infoError}<p class="form-error">{infoError}</p>{/if}
		{#if readme}
			<details bind:open={showReadme}>
				<summary>Readme</summary>
				<pre class="readme">{readme}</pre>
			</details>
		{/if}
		<div>
			<p class="label">Values (YAML) {#if loadingInfo}<span class="muted small">loading the defaults…</span>{/if}</p>
			<YamlEditor bind:value={values} bind:valid={valuesValid} label="Chart values" height="380px" />
			<div class="btn-row">
				<button class="btn small" type="button" disabled={values === defaults} onclick={() => (values = defaults)}>Restore the chart defaults</button>
				<button class="btn small" type="button" disabled={!values} onclick={() => (values = '')}>Clear (use the defaults as they are)</button>
			</div>
		</div>
		<label class="inline"><input type="checkbox" bind:checked={atomic} /> Atomic (delete the release again if the installation fails)</label>
		{#if error}<p class="form-error" role="alert">{error}</p>{/if}
		<div class="btn-row">
			<button class="btn" type="button" disabled={!!busy} onclick={dryRun}>{busy === 'dry-run' ? 'Rendering…' : 'Dry run'}</button>
			<button class="btn primary" type="submit" disabled={!!busy}>{busy === 'install' ? 'Installing…' : 'Install'}</button>
			<a class="btn" href="/kubernetes/helm">Cancel</a>
		</div>
	</form>
{/if}

<DryRun bind:open={dryOpen} result={dryResult} />

<style>
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
	section,
	form {
		margin-bottom: 16px;
	}
	h2 {
		margin: 0;
		font-size: 15px;
	}
	.repo {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px 12px;
	}
	.repo select {
		min-width: 280px;
	}
	.label {
		margin: 0 0 6px;
		font-weight: 600;
		font-size: 13px;
	}
	.small {
		font-size: 12px;
		font-weight: normal;
	}
	.search {
		margin: 12px 0 8px;
		width: min(420px, 100%);
	}
	.charts {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(280px, 1fr));
		gap: 8px;
		max-height: 380px;
		overflow: auto;
	}
	.chart {
		display: flex;
		gap: 10px;
		width: 100%;
		height: 100%;
		padding: 8px 10px;
		text-align: left;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg);
		color: var(--fg);
		cursor: pointer;
	}
	.chart:hover,
	.chart.selected {
		border-color: var(--accent);
	}
	.chart img,
	.ph {
		flex: none;
		width: 28px;
		height: 28px;
		object-fit: contain;
	}
	.ph {
		display: grid;
		place-items: center;
		border-radius: 6px;
		background: var(--bg-muted);
		font-weight: 700;
	}
	.text {
		display: grid;
		gap: 2px;
		min-width: 0;
	}
	.desc {
		font-size: 12px;
		overflow: hidden;
		display: -webkit-box;
		-webkit-line-clamp: 2;
		line-clamp: 2;
		-webkit-box-orient: vertical;
	}
	.dep {
		color: var(--warn);
		font-size: 12px;
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
		gap: 12px;
	}
	.readme {
		max-height: 360px;
		overflow: auto;
		white-space: pre-wrap;
		font-size: 12px;
	}
	a.btn {
		text-decoration: none;
		color: var(--fg);
	}
</style>
