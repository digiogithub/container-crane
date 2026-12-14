<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import Badge from '#lib/components/Badge.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import { environments as envApi, groups as groupApi, tags as tagApi } from '#lib/api/crane.ts';
	import type { DockerTls, EndpointGroup, EndpointSnapshot, Environment, EnvironmentKind, Tag } from '#lib/api/types.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { envFamily, envStatus, kindLabel, latestSnapshot } from '#lib/stores/environments.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { validateYaml, type YamlReport } from '#lib/workers/yaml-client.ts';
	import { bytes, dateTime } from '#lib/format.ts';
	import { AGENT_PORT, agentRunSnippet, agentUrl, edgeAgentRunSnippet, randomSecret } from '#lib/agent.ts';

	type Mode = 'docker_socket' | 'docker_tcp' | 'agent' | 'edge' | 'kubeconfig' | 'kubernetes_local';

	let createOpen = $state(false);
	let mode = $state<Mode>('docker_socket');
	let name = $state('');
	let url = $state('unix:///var/run/docker.sock');
	let kubeconfig = $state('');
	let yamlReport = $state<YamlReport | null>(null);
	let formError = $state<string | null>(null);
	let saving = $state(false);
	let refreshing = $state<Record<number, boolean>>({});

	// Docker TLS (tcp:// only).
	let tlsOn = $state(false);
	let tlsCa = $state('');
	let tlsCert = $state('');
	let tlsKey = $state('');
	let tlsSkip = $state(false);

	// Agent.
	let agentSecretOn = $state(false);
	let agentSecret = $state('');
	const snippet = $derived(agentRunSnippet({ secret: agentSecretOn ? agentSecret : undefined }));

	// Edge agent.
	let tunnelAddr = $state('');
	let edgeEnv = $state<Environment | null>(null);
	let edgeOpen = $state(false);
	let edgeId = $state('');
	let edgeInsecure = $state(false);
	let edgeAsync = $state(false);
	const edgeSnippet = $derived(
		edgeEnv?.edge && edgeId ? edgeAgentRunSnippet({ edgeId, edgeKey: edgeEnv.edge.edge_key, insecurePoll: edgeInsecure, asyncMode: edgeAsync }) : ''
	);

	function showEdge(env: Environment) {
		edgeEnv = env;
		edgeId = env.edge?.edge_id ?? '';
		// This server's default certificate is self-signed.
		edgeInsecure = true;
		edgeOpen = true;
	}

	/** Gives the environment a new edge ID: the running agent is refused from now on. */
	async function replaceAgent() {
		const env = edgeEnv;
		if (!env) return;
		const ok = await confirmer.confirm({
			title: 'Replace the edge agent',
			message: `Give “${env.name}” a new edge ID? The agent running now is refused at once and its tunnel closes; start an agent with the new command to reconnect. Use this when the edge ID leaked or the agent moves to another host.`,
			confirmLabel: 'New edge ID',
			danger: true
		});
		if (!ok) return;
		const r = await envApi.disassociate(env.id);
		if (!r.ok) return;
		await envs.refresh();
		const fresh = envs.list.find((e) => e.id === env.id);
		if (fresh) {
			edgeEnv = fresh;
			edgeId = fresh.edge?.edge_id ?? '';
		}
		toasts.success(`“${env.name}” has a new edge ID; restart its agent with the new command.`);
	}

	function heartbeatText(env: Environment): string {
		const e = env.edge;
		if (!e?.associated) return 'waiting for the agent';
		if (!e.last_check_in) return 'no poll yet';
		return `${e.heartbeat ? 'last poll' : 'no heartbeat since'} ${dateTime(e.last_check_in)}`;
	}

	async function copyText(text: string) {
		try {
			await navigator.clipboard.writeText(text);
			toasts.success('Copied to the clipboard.');
		} catch {
			toasts.warn('Copy failed: select the text and copy it manually.');
		}
	}

	async function copySnippet() {
		try {
			await navigator.clipboard.writeText(snippet);
			toasts.success('Copied to the clipboard.');
		} catch {
			toasts.warn('Copy failed: select the command and copy it manually.');
		}
	}

	// Edit.
	let groupList = $state<EndpointGroup[]>([]);
	let tagList = $state<Tag[]>([]);
	let editOpen = $state(false);
	let editing = $state<Environment | null>(null);
	let eName = $state('');
	let eUrl = $state('');
	let ePublic = $state('');
	let eGroup = $state(1);
	let eTags = $state<number[]>([]);
	let eError = $state<string | null>(null);

	const groupName = (id: number | null | undefined) => groupList.find((g) => g.Id === id)?.Name;
	const tagName = (id: number) => tagList.find((t) => t.ID === id)?.Name ?? `#${id}`;

	async function loadMeta() {
		const [g, t] = await Promise.all([groupApi.list(), tagApi.list()]);
		if (g.ok) groupList = g.data ?? [];
		if (t.ok) tagList = t.data ?? [];
	}

	onMount(() => {
		void envs.refresh();
		if (session.isAdmin) void loadMeta();
	});

	function openEdit(env: Environment) {
		editing = env;
		eName = env.name;
		eUrl = env.url;
		ePublic = env.public_url ?? '';
		eGroup = env.group_id ?? 1;
		eTags = [...(env.tag_ids ?? [])];
		eError = null;
		editOpen = true;
	}

	async function saveEdit(e: SubmitEvent) {
		e.preventDefault();
		if (!editing) return;
		eError = null;
		const docker = envFamily(editing.kind) === 'docker';
		const r = await envApi.update(editing.id, {
			Name: eName.trim(),
			...(docker && eUrl.trim() !== editing.url ? { URL: eUrl.trim() } : {}),
			PublicURL: ePublic.trim(),
			GroupID: eGroup,
			TagIDs: eTags
		});
		if (!r.ok) return void (eError = r.error.text);
		editOpen = false;
		toasts.success(`Environment ${eName.trim()} saved.`);
		await envs.refresh();
	}

	async function readFile(e: Event & { currentTarget: HTMLInputElement }, set: (text: string) => void) {
		const f = e.currentTarget.files?.[0];
		if (f) set(await f.text());
	}

	function setMode(m: Mode) {
		mode = m;
		if (m === 'docker_socket') url = 'unix:///var/run/docker.sock';
		else if (m === 'docker_tcp') url = 'tcp://';
		else if (m === 'edge') url = typeof window === 'undefined' ? '' : window.location.origin;
		else url = '';
		if (m === 'agent' && !agentSecret) agentSecret = randomSecret();
	}

	function openCreate() {
		name = '';
		kubeconfig = '';
		yamlReport = null;
		formError = null;
		tlsOn = false;
		tlsCa = tlsCert = tlsKey = '';
		tlsSkip = false;
		agentSecretOn = false;
		agentSecret = '';
		tunnelAddr = '';
		setMode('docker_socket');
		createOpen = true;
	}

	// Validate the kubeconfig in the YAML worker as the user types.
	$effect(() => {
		const text = kubeconfig;
		if (mode !== 'kubeconfig' || !text.trim()) {
			yamlReport = null;
			return;
		}
		const t = setTimeout(async () => {
			const report = await validateYaml(text);
			if (text === kubeconfig) yamlReport = report;
		}, 250);
		return () => clearTimeout(t);
	});

	function kubeconfigProblem(text: string, report: YamlReport | null): string | null {
		if (!text.trim()) return 'Paste a kubeconfig.';
		if (report && !report.ok) {
			const d = report.diagnostics[0];
			return d ? `YAML error${d.line ? ` at line ${d.line}, column ${d.column}` : ''}: ${d.message}` : 'Invalid YAML.';
		}
		if (!/^\s*clusters\s*:/m.test(text)) return 'This does not look like a kubeconfig (no "clusters:" section).';
		return null;
	}

	function urlProblem(): string | null {
		if (mode === 'docker_socket' && !/^unix:\/\/\/.+/.test(url)) return 'Use unix:///path/to/docker.sock.';
		if (mode === 'docker_tcp' && !/^tcp:\/\/[^/:]+:\d+\/?$/.test(url)) return 'Use tcp://host:port.';
		return null;
	}

	async function create(e: SubmitEvent) {
		e.preventDefault();
		formError = null;
		if (!name.trim()) return void (formError = 'Give the environment a name.');
		let kind: EnvironmentKind = 'docker';
		let config: string | undefined;
		if (mode === 'kubeconfig') {
			const report = await validateYaml(kubeconfig);
			yamlReport = report;
			const problem = kubeconfigProblem(kubeconfig, report);
			if (problem) return void (formError = problem);
			kind = 'kubernetes_kubeconfig';
			config = kubeconfig;
		} else if (mode === 'kubernetes_local') {
			kind = 'kubernetes_local';
		} else if (mode === 'agent') {
			const normalized = agentUrl(url);
			if (!normalized) return void (formError = `Use the agent's host and port, e.g. 10.0.0.5:${AGENT_PORT}.`);
			kind = 'docker_agent';
			url = normalized;
		} else if (mode === 'edge') {
			if (!/^https?:\/\/[^/\s]+\/?$/.test(url.trim())) return void (formError = 'Use the http(s) address agents reach this server at, e.g. https://crane.example.com.');
			if (tunnelAddr.trim() && !/^[^\s/|]+:\d{1,5}$/.test(tunnelAddr.trim())) return void (formError = 'The tunnel address is host:port.');
			kind = 'docker_edge_agent';
		} else {
			const problem = urlProblem();
			if (problem) return void (formError = problem);
		}
		let tls: DockerTls | undefined;
		if (mode === 'docker_tcp' && tlsOn) {
			if (!!tlsCert.trim() !== !!tlsKey.trim()) return void (formError = 'A client certificate needs its key (and the other way round).');
			tls = { ca_pem: tlsCa.trim() || null, cert_pem: tlsCert.trim() || null, key_pem: tlsKey.trim() || null, skip_verify: tlsSkip };
		}
		saving = true;
		const r = await envApi.create({
			name: name.trim(),
			kind,
			url: url.trim(),
			...(config ? { kubeconfig: config } : {}),
			...(tls ? { tls } : {}),
			...(mode === 'edge' && tunnelAddr.trim() ? { tunnel_addr: tunnelAddr.trim() } : {})
		});
		saving = false;
		if (!r.ok) return void (formError = r.error.text);
		createOpen = false;
		toasts.success(`Environment “${name.trim()}” added.`);
		await envs.refresh();
		if (r.data?.edge) {
			// The agent is not running yet: show how to start it.
			showEdge(r.data);
		} else if (r.data?.id != null) {
			envs.select(r.data.id);
			void snapshot(r.data);
		}
	}

	async function snapshot(env: Environment) {
		refreshing = { ...refreshing, [env.id]: true };
		const r = await envApi.snapshot(env.id);
		refreshing = { ...refreshing, [env.id]: false };
		if (r.ok) await envs.refresh();
	}

	async function remove(env: Environment) {
		const ok = await confirmer.confirm({
			title: 'Remove environment',
			message: `Remove “${env.name}”? Containers and clusters are not touched; only this instance forgets the environment.`,
			confirmLabel: 'Remove',
			danger: true
		});
		if (!ok) return;
		const r = await envApi.remove(env.id);
		if (r.ok) {
			toasts.success(`Environment “${env.name}” removed.`);
			await envs.refresh();
		}
	}

	function containerSummary(snap: EndpointSnapshot): string {
		const parts = [`${snap.RunningContainerCount ?? 0} running`, `${snap.StoppedContainerCount ?? 0} stopped`];
		if (snap.HealthyContainerCount || snap.UnhealthyContainerCount) parts.push(`${snap.HealthyContainerCount ?? 0} healthy`, `${snap.UnhealthyContainerCount ?? 0} unhealthy`);
		return parts.join(' · ');
	}

	function open(env: Environment) {
		envs.select(env.id);
		void goto(envFamily(env.kind) === 'kubernetes' ? '/kubernetes/pods' : '/docker/containers');
	}
</script>

<svelte:head><title>Environments · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Environments</h1>
	<div class="btn-row">
		<button class="btn" type="button" onclick={() => envs.refresh()} disabled={envs.loading}>{envs.loading ? 'Refreshing…' : 'Refresh'}</button>
		{#if session.isAdmin}
			<button class="btn primary" type="button" onclick={openCreate}>Add environment</button>
		{/if}
	</div>
</div>

{#if envs.error}
	<ErrorState error={envs.error} onretry={() => envs.refresh()} />
{/if}

{#if envs.loaded && envs.list.length === 0}
	<div class="card">
		<p>No environments yet.</p>
		{#if session.isAdmin}
			<p class="muted">Add the local Docker daemon (<code>unix:///var/run/docker.sock</code>), a remote Docker API, or a Kubernetes cluster from a kubeconfig.</p>
		{:else}
			<p class="muted">An administrator has to give you access to an environment.</p>
		{/if}
	</div>
{/if}

<div class="grid">
	{#each envs.list as env (env.id)}
		{@const endpoint = envs.endpoints[env.id]}
		{@const status = envStatus(endpoint)}
		{@const snap = latestSnapshot(endpoint)}
		{@const family = envFamily(env.kind)}
		<article class="card env" class:selected={env.id === envs.selectedId}>
			<header>
				<h2><button type="button" class="link" onclick={() => open(env)}>{env.name}</button></h2>
				<Badge tone={status === 'up' ? 'ok' : status === 'down' ? 'danger' : 'muted'}>{status}</Badge>
			</header>
			<p class="muted kind">
				{kindLabel(env.kind)}{env.url ? ` · ${env.url}` : ''}{env.tls_enabled ? ' · TLS' : ''}{groupName(env.group_id) && env.group_id !== 1 ? ` · group ${groupName(env.group_id)}` : ''}
			</p>
			{#if env.edge}
				<p class="edge-state">
					<Badge tone={env.edge.heartbeat ? 'ok' : 'muted'}>{env.edge.heartbeat ? 'heartbeat' : 'no heartbeat'}</Badge>
					{#if env.edge.async_mode}
						<Badge tone="muted">async</Badge>
					{:else}
						<Badge tone={env.edge.tunnel === 'ACTIVE' ? 'ok' : 'muted'}>tunnel {env.edge.tunnel.toLowerCase()}</Badge>
					{/if}
					<span class="muted">{heartbeatText(env)}{env.edge.agent_version ? ` · agent ${env.edge.agent_version}` : ''}</span>
				</p>
			{/if}
			{#if env.tag_ids?.length}
				<p class="tags">{#each env.tag_ids as t (t)}<span class="tag">{tagName(t)}</span>{/each}</p>
			{/if}
			{#if snap}
				<dl class="props">
					{#if family === 'docker'}
						<dt>Containers</dt>
						<dd>{containerSummary(snap)}</dd>
						<dt>Images / volumes</dt>
						<dd>{snap.ImageCount ?? 0} / {snap.VolumeCount ?? 0}</dd>
						{#if snap.DockerVersion}<dt>Docker</dt><dd>{snap.DockerVersion}</dd>{/if}
					{:else}
						{#if snap.KubernetesVersion}<dt>Kubernetes</dt><dd>{snap.KubernetesVersion}</dd>{/if}
						{#if snap.NodeCount != null}<dt>Nodes</dt><dd>{snap.NodeCount}</dd>{/if}
					{/if}
					{#if snap.TotalCPU}<dt>CPU / memory</dt><dd>{snap.TotalCPU} CPU · {bytes(snap.TotalMemory)}</dd>{/if}
					{#if snap.Time}<dt>Snapshot</dt><dd>{dateTime(snap.Time)}</dd>{/if}
				</dl>
			{:else}
				<p class="muted">No snapshot yet.</p>
			{/if}
			<footer class="btn-row">
				<button class="btn" type="button" onclick={() => open(env)}>Open</button>
				<button class="btn" type="button" onclick={() => snapshot(env)} disabled={refreshing[env.id]}>{refreshing[env.id] ? 'Refreshing…' : 'Refresh snapshot'}</button>
				{#if session.isAdmin}
					{#if env.edge}
						<button class="btn" type="button" onclick={() => showEdge(env)}>Agent command</button>
					{/if}
					<button class="btn" type="button" onclick={() => openEdit(env)}>Edit</button>
					<button class="btn" type="button" onclick={() => remove(env)}>Remove</button>
				{/if}
			</footer>
		</article>
	{/each}
</div>

<Modal bind:open={createOpen} title="Add environment" wide={mode === 'kubeconfig' || mode === 'agent' || mode === 'edge'}>
	<form id="env-create" class="form" onsubmit={create}>
		<label>Name <input class="input" required bind:value={name} placeholder="local" /></label>
		<fieldset class="modes">
			<legend class="sr-only">Type</legend>
			<label class="inline"><input type="radio" name="mode" checked={mode === 'docker_socket'} onchange={() => setMode('docker_socket')} /> Docker (local socket)</label>
			<label class="inline"><input type="radio" name="mode" checked={mode === 'docker_tcp'} onchange={() => setMode('docker_tcp')} /> Docker (TCP API)</label>
			<label class="inline"><input type="radio" name="mode" checked={mode === 'agent'} onchange={() => setMode('agent')} /> Docker (agent)</label>
			<label class="inline"><input type="radio" name="mode" checked={mode === 'edge'} onchange={() => setMode('edge')} /> Docker or Kubernetes (edge agent)</label>
			<label class="inline"><input type="radio" name="mode" checked={mode === 'kubeconfig'} onchange={() => setMode('kubeconfig')} /> Kubernetes (kubeconfig)</label>
			<label class="inline"><input type="radio" name="mode" checked={mode === 'kubernetes_local'} onchange={() => setMode('kubernetes_local')} /> Kubernetes (in-cluster)</label>
		</fieldset>
		{#if mode === 'docker_socket' || mode === 'docker_tcp'}
			<label
				>URL <span class="hint">{mode === 'docker_socket' ? 'Path of the Docker socket on the server host.' : 'Docker API without TLS, e.g. tcp://10.0.0.5:2375.'}</span>
				<input class="input mono" required bind:value={url} />
			</label>
			{#if mode === 'docker_tcp'}
				<label class="inline"><input type="checkbox" bind:checked={tlsOn} /> Use TLS</label>
				{#if tlsOn}
					<label
						>CA certificate (PEM) <span class="hint">Leave empty to trust the system roots.</span>
						<textarea class="input" rows="3" spellcheck="false" bind:value={tlsCa}></textarea>
						<input type="file" accept=".pem,.crt" aria-label="Load CA certificate file" onchange={(e) => readFile(e, (t) => (tlsCa = t))} />
					</label>
					<label
						>Client certificate (PEM) <span class="hint">For mutual TLS (Docker's --tlsverify setup).</span>
						<textarea class="input" rows="3" spellcheck="false" bind:value={tlsCert}></textarea>
						<input type="file" accept=".pem,.crt" aria-label="Load client certificate file" onchange={(e) => readFile(e, (t) => (tlsCert = t))} />
					</label>
					<label
						>Client key (PEM)
						<textarea class="input" rows="3" spellcheck="false" bind:value={tlsKey}></textarea>
						<input type="file" accept=".pem,.key" aria-label="Load client key file" onchange={(e) => readFile(e, (t) => (tlsKey = t))} />
					</label>
					<label class="inline"><input type="checkbox" bind:checked={tlsSkip} /> Skip server certificate verification (encrypted, not authenticated)</label>
				{/if}
			{/if}
		{:else if mode === 'agent'}
			<p class="muted">
				Reaches a remote Docker host through the standard agent (compatible with existing Portainer agents). The server trusts the agent's certificate the first time it connects and refuses a different one afterwards.
			</p>
			<div>
				<p class="step">1. Start the agent on the Docker host</p>
				<pre class="snippet mono">{snippet}</pre>
				<div class="btn-row"><button class="btn small" type="button" onclick={copySnippet}>Copy command</button></div>
			</div>
			<label class="inline"><input type="checkbox" bind:checked={agentSecretOn} /> Use a shared secret (recommended)</label>
			{#if agentSecretOn}
				<label
					>Shared secret <span class="hint"
						>The agent only accepts a server that knows it. Start this server with the same value (<code>AGENT_SECRET</code> environment variable or <code>--agent-secret</code>); it applies to every agent it talks to.</span
					>
					<input class="input mono" bind:value={agentSecret} />
				</label>
			{:else}
				<p class="hint">Without a secret, the agent trusts the first server that contacts it. Restrict port {AGENT_PORT} to this server's address.</p>
			{/if}
			<label
				>2. Agent address <span class="hint">Host or IP of the Docker host and the agent port, e.g. 10.0.0.5:{AGENT_PORT}.</span>
				<input class="input mono" required bind:value={url} placeholder="10.0.0.5:{AGENT_PORT}" />
			</label>
		{:else if mode === 'edge'}
			<p class="muted">
				The edge agent (compatible with existing Portainer edge agents) polls this server and opens an encrypted tunnel to it only when needed, so the host needs no inbound port. After adding the environment you get its edge key and the command that starts the agent.
			</p>
			<label
				>Server URL <span class="hint">Address the agent uses to reach this server's API.</span>
				<input class="input mono" required bind:value={url} placeholder="https://crane.example.com" />
			</label>
			<label
				>Tunnel address <span class="hint">host:port of this server's tunnel listener as seen by the agent. Leave empty for the URL's host and the tunnel port (8000 by default).</span>
				<input class="input mono" bind:value={tunnelAddr} placeholder="crane.example.com:8000" />
			</label>
		{:else if mode === 'kubeconfig'}
			<label
				>Kubeconfig <span class="hint">Stored encrypted on the server. The current context is used.</span>
				<textarea class="input" rows="14" spellcheck="false" bind:value={kubeconfig} placeholder="apiVersion: v1&#10;kind: Config&#10;clusters: …"></textarea>
			</label>
			{#if yamlReport}
				{@const problem = kubeconfigProblem(kubeconfig, yamlReport)}
				<p class={problem ? 'form-error' : 'muted'} aria-live="polite">{problem ?? `Valid YAML (${yamlReport.documents} document${yamlReport.documents === 1 ? '' : 's'}).`}</p>
			{/if}
		{:else}
			<p class="muted">Uses the service account of the pod this server runs in.</p>
		{/if}
		{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
	</form>
	{#snippet actions()}
		<button class="btn" type="button" onclick={() => (createOpen = false)}>Cancel</button>
		<button class="btn primary" type="submit" form="env-create" disabled={saving}>{saving ? 'Adding…' : 'Add'}</button>
	{/snippet}
</Modal>

<Modal bind:open={edgeOpen} title="Edge agent for {edgeEnv?.name ?? ''}" wide>
	{#if edgeEnv?.edge}
		<div class="form edge-modal">
			<p class="muted">
				Only an agent started with this environment's edge ID is accepted. The edge ID is the agent's credential: keep it secret.
				{edgeEnv.edge.associated ? 'The agent has polled already.' : 'The agent has not polled yet.'}
			</p>
			{#if edgeEnv.edge.edge_id}
				<div>
					<p class="step">Edge ID</p>
					<pre class="snippet wrap mono">{edgeEnv.edge.edge_id}</pre>
				</div>
			{/if}
			<div>
				<p class="step">Edge key</p>
				<pre class="snippet wrap mono">{edgeEnv.edge.edge_key}</pre>
				<div class="btn-row"><button class="btn small" type="button" onclick={() => copyText(edgeEnv?.edge?.edge_key ?? '')}>Copy key</button></div>
			</div>
			<label class="inline"><input type="checkbox" bind:checked={edgeInsecure} /> Accept a self-signed server certificate (<code>EDGE_INSECURE_POLL</code>)</label>
			<label class="inline"><input type="checkbox" bind:checked={edgeAsync} /> Async mode (<code>EDGE_ASYNC</code>): no tunnel; the agent sends snapshots and runs queued start, stop, restart, kill and delete commands</label>
			<div>
				<p class="step">Start the agent on the Docker host</p>
				{#if edgeSnippet}
					<pre class="snippet wrap mono">{edgeSnippet}</pre>
				{:else}
					<p class="muted">Only administrators see the edge ID the agent needs.</p>
				{/if}
				<div class="btn-row"><button class="btn small" type="button" onclick={() => copyText(edgeSnippet)}>Copy command</button></div>
			</div>
			<p class="hint wrap-text">Server {edgeEnv.edge.server_url} · tunnel {edgeEnv.edge.tunnel_addr} · polls every {edgeEnv.edge.checkin_interval} s.</p>
		</div>
	{/if}
	{#snippet actions()}
		{#if edgeEnv?.edge?.edge_id}
			<button class="btn danger" type="button" onclick={replaceAgent}>New edge ID…</button>
		{/if}
		<button class="btn primary" type="button" onclick={() => { edgeOpen = false; void envs.refresh(); }}>Done</button>
	{/snippet}
</Modal>

<Modal bind:open={editOpen} title="Edit {editing?.name ?? ''}">
	{#if editing}
		<form id="env-edit" class="form" onsubmit={saveEdit}>
			<label>Name <input class="input" required bind:value={eName} /></label>
			{#if envFamily(editing.kind) === 'docker'}
				<label>URL <input class="input mono" required bind:value={eUrl} /></label>
			{/if}
			<label>Public URL <span class="hint">Host used for published-port links, e.g. https://apps.example.com.</span><input class="input" bind:value={ePublic} /></label>
			<label
				>Group
				<select class="input" bind:value={eGroup}>
					{#each groupList as g (g.Id)}<option value={g.Id}>{g.Name}</option>{/each}
				</select>
			</label>
			{#if tagList.length}
				<fieldset class="modes">
					<legend>Tags</legend>
					{#each tagList as t (t.ID)}<label class="inline"><input type="checkbox" value={t.ID} bind:group={eTags} /> {t.Name}</label>{/each}
				</fieldset>
			{:else}
				<p class="muted">No tags yet (Settings → Groups & tags).</p>
			{/if}
			{#if eError}<p class="form-error" role="alert">{eError}</p>{/if}
		</form>
	{/if}
	{#snippet actions()}
		<button class="btn" type="button" onclick={() => (editOpen = false)}>Cancel</button>
		<button class="btn primary" type="submit" form="env-edit">Save</button>
	{/snippet}
</Modal>

<style>
	.edge-state {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px;
		margin: 0;
		font-size: 12.5px;
	}
	.tags {
		display: flex;
		flex-wrap: wrap;
		gap: 4px;
		margin: 0;
	}
	.tag {
		padding: 0 8px;
		border: 1px solid var(--border);
		border-radius: 999px;
		font-size: 12px;
		background: var(--bg-muted);
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(320px, 1fr));
		gap: 16px;
	}
	.env {
		display: flex;
		flex-direction: column;
		gap: 10px;
	}
	.env.selected {
		border-color: var(--accent);
	}
	header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
	}
	h2 {
		margin: 0;
		font-size: 16px;
	}
	.link {
		padding: 0;
		border: 0;
		background: none;
		color: var(--accent);
		font-weight: 600;
		cursor: pointer;
	}
	.kind {
		margin: 0;
		font-size: 12.5px;
		overflow-wrap: anywhere;
	}
	footer {
		margin-top: auto;
	}
	.step {
		margin: 0 0 6px;
		font-weight: 600;
		font-size: 13px;
	}
	.snippet {
		margin: 0 0 8px;
		padding: 10px 12px;
		overflow-x: auto;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg-muted);
		font-size: 12.5px;
		white-space: pre;
	}
	/* Long keys and commands wrap inside their box: no horizontal scrolling. */
	.edge-modal,
	.edge-modal > div {
		min-width: 0;
		max-width: 100%;
	}
	.snippet.wrap {
		overflow-x: hidden;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		word-break: break-all;
	}
	.wrap-text {
		overflow-wrap: anywhere;
	}
	.modes {
		display: grid;
		gap: 6px;
		margin: 0;
		padding: 0;
		border: 0;
	}
</style>
