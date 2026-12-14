<script lang="ts">
	import { untrack } from 'svelte';
	import { goto } from '$app/navigation';
	import KeyValueEditor from '#lib/components/KeyValueEditor.svelte';
	import ManifestReview from '#lib/components/ManifestReview.svelte';
	import CodeEditor from '#lib/editor/CodeEditor.svelte';
	import { kube } from '#lib/api/kube.ts';
	import { helper, type IngressController, type StepResult } from '#lib/api/kube-apply.ts';
	import {
		SERVICE_TYPES,
		WORKLOAD_KINDS,
		appProblems,
		buildManifests,
		emptyProbe,
		planApp,
		portName,
		type AppForm,
		type LiveApp,
		type PlanItem,
		type ProbeSpec
	} from '#lib/kube-app.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { toYaml } from '#lib/workers/yaml-client.ts';

	/** Guided create/edit form of a Kubernetes application (workload + Service + Ingress). */
	interface Props {
		initial: AppForm;
		/** Set when editing: kind, name and namespace are then fixed. */
		editing?: boolean;
		live?: LiveApp;
		warnings?: string[];
	}
	let { initial, editing = false, live = {}, warnings = [] }: Props = $props();

	const env = envs.selectedId!;
	const api = kube(env);
	const h = helper(env);

	// The form starts from `initial` once; later changes of the prop are not followed.
	let form = $state<AppForm>(untrack(() => structuredClone($state.snapshot(initial)) as AppForm));
	let problems = $state<string[]>([]);
	let plan = $state<PlanItem[] | null>(null);
	let manifestYaml = $state('');

	// Names offered in the pickers of the chosen namespace.
	let configMaps = $state<string[]>([]);
	let secrets = $state<string[]>([]);
	let claims = $state<string[]>([]);
	let classes = $state<IngressController[]>([]);
	let classesError = $state<string | null>(null);

	$effect(() => {
		const ns = form.namespace.trim();
		if (!ns) return;
		let stale = false;
		void Promise.all([api.configMaps(ns, { quiet: true }), api.secrets(ns, { quiet: true }), api.pvcs(ns, { quiet: true }), h.ingressControllers({ namespace: ns, allowedOnly: true })]).then(
			([cm, sec, pvc, ic]) => {
				if (stale) return;
				configMaps = cm.ok ? cm.data.items.map((x) => x.metadata.name) : [];
				secrets = sec.ok ? sec.data.items.map((x) => x.metadata.name) : [];
				claims = pvc.ok ? pvc.data.items.map((x) => x.metadata.name) : [];
				classes = ic.ok ? (ic.data ?? []) : [];
				classesError = ic.ok ? null : ic.error.kind === 'forbidden' ? 'You may not list the ingress classes of this namespace.' : ic.error.text;
			}
		);
		return () => (stale = true);
	});

	// Live manifest preview (debounced; YAML rendered in the worker).
	$effect(() => {
		const objects = buildManifests($state.snapshot(form) as AppForm);
		const t = setTimeout(async () => {
			const docs = await Promise.all(objects.map((o) => toYaml(o)));
			manifestYaml = docs.join('---\n');
		}, 300);
		return () => clearTimeout(t);
	});

	function addPort() {
		form.ports.push({ name: '', containerPort: 80, servicePort: null, nodePort: null, protocol: 'TCP' });
	}
	function addEnv() {
		form.env.push({ name: '', source: 'value', value: '', ref: '', key: '' });
	}
	function addVolume() {
		form.volumes.push({ source: 'pvc', ref: '', mountPath: '', subPath: '', readOnly: false });
	}
	const num = (v: unknown): number | null => (v === '' || v == null || Number.isNaN(Number(v)) ? null : Number(v));

	function review(e: SubmitEvent) {
		e.preventDefault();
		const f = $state.snapshot(form) as AppForm;
		problems = appProblems(f);
		if (problems.length) return;
		plan = planApp(f, live);
	}

	function applied(results: StepResult[]) {
		if (results.some((r) => r.error)) return;
		toasts.success(`${form.kind} ${form.name} ${editing ? 'updated' : 'created'} in ${form.namespace}.`);
		void goto('/kubernetes/deployments');
	}
</script>

{#snippet probeFields(id: string, label: string, p: ProbeSpec)}
	<fieldset class="probe">
		<legend>{label}</legend>
		<div class="grid">
			<label
				>Check
				<select class="input" bind:value={p.type}>
					<option value="none">None</option>
					<option value="http">HTTP GET</option>
					<option value="tcp">TCP connect</option>
					<option value="exec">Command</option>
				</select>
			</label>
			{#if p.type === 'http'}<label>Path <input class="input mono" bind:value={p.path} /></label>{/if}
			{#if p.type === 'http' || p.type === 'tcp'}
				<label
					>Port <input class="input" type="number" min="1" max="65535" value={p.port ?? ''} oninput={(e) => (p.port = num(e.currentTarget.value))} list="{id}-ports" /></label
				>
				<datalist id="{id}-ports">{#each form.ports as port, i (i)}<option value={port.containerPort}></option>{/each}</datalist>
			{/if}
			{#if p.type === 'exec'}<label>Command <input class="input mono" placeholder="cat /tmp/healthy" bind:value={p.command} /></label>{/if}
			{#if p.type !== 'none'}
				<label>Initial delay (s) <input class="input" type="number" min="0" bind:value={p.initialDelaySeconds} /></label>
				<label>Period (s) <input class="input" type="number" min="1" bind:value={p.periodSeconds} /></label>
			{/if}
		</div>
	</fieldset>
{/snippet}

{#if plan}
	<section class="card">
		<ManifestReview {env} items={plan} namespace={form.namespace} applyLabel={editing ? 'Apply changes' : 'Create application'} onapplied={applied} oncancel={() => (plan = null)} />
	</section>
{:else}
	<form class="form app" onsubmit={review} novalidate>
		{#if warnings.length}
			<div class="card warn" role="note">
				<strong>Some settings of this workload are not shown in the form</strong>
				<ul>{#each warnings as w, i (i)}<li>{w}</li>{/each}</ul>
			</div>
		{/if}

		<fieldset class="card">
			<legend>Application</legend>
			<div class="grid">
				<label
					>Type
					<select class="input" bind:value={form.kind} disabled={editing}>
						{#each WORKLOAD_KINDS as k (k)}<option value={k}>{k}</option>{/each}
					</select>
				</label>
				<label>Name <input class="input mono" required bind:value={form.name} disabled={editing} autocomplete="off" /></label>
				<label
					>Namespace
					<input class="input mono" list="app-namespaces" bind:value={form.namespace} disabled={editing} />
					<datalist id="app-namespaces">{#each kubeNs.names as ns (ns)}<option value={ns}></option>{/each}</datalist>
				</label>
			</div>
			<div class="grid">
				<label class="wide">Image <input class="input mono" required placeholder="nginx:1.27" bind:value={form.image} /></label>
				<label
					>Pull policy
					<select class="input" bind:value={form.imagePullPolicy}>
						<option value="">Default</option>
						<option value="IfNotPresent">If not present</option>
						<option value="Always">Always</option>
						<option value="Never">Never</option>
					</select>
				</label>
				{#if form.kind !== 'DaemonSet'}
					<label>Replicas <input class="input" type="number" min="0" max="1000" bind:value={form.replicas} /></label>
				{:else}
					<p class="hint">A DaemonSet runs one pod on every eligible node.</p>
				{/if}
			</div>
			<div>
				<p class="label">Labels <span class="muted small">(app.kubernetes.io/name is set from the name)</span></p>
				<KeyValueEditor bind:rows={form.labels} noun="label" keyPlaceholder="key" />
			</div>
		</fieldset>

		<fieldset class="card">
			<legend>Ports and networking</legend>
			{#each form.ports as p, i (i)}
				<div class="row ports">
					<label>Container port <input class="input" type="number" min="1" max="65535" bind:value={p.containerPort} /></label>
					<label
						>Protocol
						<select class="input" bind:value={p.protocol}><option>TCP</option><option>UDP</option></select>
					</label>
					<label>Name <input class="input mono" placeholder={portName({ ...p, name: '' })} bind:value={p.name} /></label>
					{#if form.service.enabled}
						<label
							>Service port <input
								class="input"
								type="number"
								min="1"
								max="65535"
								placeholder={String(p.containerPort)}
								value={p.servicePort ?? ''}
								oninput={(e) => (p.servicePort = num(e.currentTarget.value))}
							/></label
						>
						{#if form.service.type !== 'ClusterIP'}
							<label
								>Node port <input class="input" type="number" min="1" max="65535" placeholder="auto" value={p.nodePort ?? ''} oninput={(e) => (p.nodePort = num(e.currentTarget.value))} /></label
							>
						{/if}
					{/if}
					<button class="btn small" type="button" aria-label="Remove port {i + 1}" onclick={() => form.ports.splice(i, 1)}>Remove</button>
				</div>
			{/each}
			<div class="btn-row"><button class="btn small" type="button" onclick={addPort}>Add port</button></div>

			<label class="inline"><input type="checkbox" bind:checked={form.service.enabled} /> Expose with a Service</label>
			{#if form.service.enabled}
				<div class="grid">
					<label
						>Service type
						<select class="input" bind:value={form.service.type}>
							{#each SERVICE_TYPES as t (t)}<option value={t}>{t}</option>{/each}
						</select>
					</label>
					<label>Service name <input class="input mono" placeholder={form.name || 'same as the application'} bind:value={form.service.name} disabled={editing && !!live.service} /></label>
				</div>
				<label class="inline"><input type="checkbox" bind:checked={form.ingress.enabled} /> Publish through an Ingress</label>
				{#if form.ingress.enabled}
					<div class="grid">
						<label
							>Ingress class
							<select class="input" bind:value={form.ingress.className}>
								<option value="">Cluster default</option>
								{#each classes as c (c.ClassName)}<option value={c.ClassName}>{c.ClassName} ({c.Type})</option>{/each}
								{#if form.ingress.className && !classes.some((c) => c.ClassName === form.ingress.className)}
									<option value={form.ingress.className}>{form.ingress.className} (not allowed here)</option>
								{/if}
							</select>
						</label>
						<label>Host <input class="input mono" placeholder="app.example.com" bind:value={form.ingress.host} /></label>
						<label>Path <input class="input mono" bind:value={form.ingress.path} /></label>
						<label
							>Path type
							<select class="input" bind:value={form.ingress.pathType}>
								<option>Prefix</option><option>Exact</option><option>ImplementationSpecific</option>
							</select>
						</label>
						<label
							>Service port
							<select class="input" value={form.ingress.servicePort ?? ''} onchange={(e) => (form.ingress.servicePort = num(e.currentTarget.value))}>
								<option value="">First port</option>
								{#each form.ports as p, i (i)}<option value={p.servicePort ?? p.containerPort}>{p.servicePort ?? p.containerPort}</option>{/each}
							</select>
						</label>
						<label
							>TLS secret
							<input class="input mono" list="app-secrets" placeholder="none" bind:value={form.ingress.tlsSecret} />
						</label>
					</div>
					{#if classesError}<p class="hint">{classesError}</p>{/if}
				{/if}
			{/if}
		</fieldset>

		<fieldset class="card">
			<legend>Environment variables</legend>
			{#each form.env as e, i (i)}
				<div class="row env">
					<label>Name <input class="input mono" bind:value={e.name} /></label>
					<label
						>Source
						<select class="input" bind:value={e.source}>
							<option value="value">Value</option>
							<option value="configMap">ConfigMap key</option>
							<option value="secret">Secret key</option>
						</select>
					</label>
					{#if e.source === 'value'}
						<label class="wide">Value <input class="input mono" bind:value={e.value} /></label>
					{:else}
						<label
							>{e.source === 'secret' ? 'Secret' : 'ConfigMap'}
							<input class="input mono" list={e.source === 'secret' ? 'app-secrets' : 'app-configmaps'} bind:value={e.ref} />
						</label>
						<label>Key <input class="input mono" bind:value={e.key} /></label>
					{/if}
					<button class="btn small" type="button" aria-label="Remove variable {i + 1}" onclick={() => form.env.splice(i, 1)}>Remove</button>
				</div>
			{/each}
			<div class="btn-row"><button class="btn small" type="button" onclick={addEnv}>Add variable</button></div>
		</fieldset>

		<fieldset class="card">
			<legend>Volumes</legend>
			{#each form.volumes as v, i (i)}
				<div class="row vols">
					<label
						>Source
						<select class="input" bind:value={v.source}>
							<option value="pvc">Volume claim</option>
							<option value="configMap">ConfigMap</option>
							<option value="secret">Secret</option>
						</select>
					</label>
					<label
						>Name
						<input class="input mono" list={v.source === 'pvc' ? 'app-claims' : v.source === 'secret' ? 'app-secrets' : 'app-configmaps'} bind:value={v.ref} />
					</label>
					<label>Mount path <input class="input mono" placeholder="/data" bind:value={v.mountPath} /></label>
					<label>Sub path <input class="input mono" placeholder="optional" bind:value={v.subPath} /></label>
					<label class="inline"><input type="checkbox" bind:checked={v.readOnly} /> Read-only</label>
					<button class="btn small" type="button" aria-label="Remove volume {i + 1}" onclick={() => form.volumes.splice(i, 1)}>Remove</button>
				</div>
			{/each}
			<div class="btn-row"><button class="btn small" type="button" onclick={addVolume}>Add volume</button></div>
		</fieldset>

		<fieldset class="card">
			<legend>Resources</legend>
			<div class="grid">
				<label>CPU request <input class="input mono" placeholder="250m" bind:value={form.resources.cpuRequest} /></label>
				<label>CPU limit <input class="input mono" placeholder="1" bind:value={form.resources.cpuLimit} /></label>
				<label>Memory request <input class="input mono" placeholder="128Mi" bind:value={form.resources.memoryRequest} /></label>
				<label>Memory limit <input class="input mono" placeholder="512Mi" bind:value={form.resources.memoryLimit} /></label>
			</div>
		</fieldset>

		<fieldset class="card">
			<legend>Health checks</legend>
			{@render probeFields('liveness', 'Liveness (restart when failing)', form.liveness)}
			{@render probeFields('readiness', 'Readiness (receive traffic when passing)', form.readiness)}
			<div class="btn-row">
				<button
					class="btn small"
					type="button"
					onclick={() => {
						form.liveness = emptyProbe();
						form.readiness = emptyProbe();
					}}>Clear health checks</button
				>
			</div>
		</fieldset>

		<details class="card">
			<summary>Generated manifests</summary>
			<CodeEditor value={manifestYaml} readonly label="Generated manifests" height="360px" />
		</details>

		<datalist id="app-configmaps">{#each configMaps as n (n)}<option value={n}></option>{/each}</datalist>
		<datalist id="app-secrets">{#each secrets as n (n)}<option value={n}></option>{/each}</datalist>
		<datalist id="app-claims">{#each claims as n (n)}<option value={n}></option>{/each}</datalist>

		{#if problems.length}
			<div class="form-error" role="alert">
				<ul>{#each problems as p, i (i)}<li>{p}</li>{/each}</ul>
			</div>
		{/if}
		<div class="btn-row">
			<button class="btn primary" type="submit">Review and {editing ? 'apply' : 'create'}</button>
			<a class="btn" href="/kubernetes/deployments">Cancel</a>
		</div>
	</form>
{/if}

<style>
	fieldset {
		display: grid;
		gap: 10px;
		margin: 0;
	}
	legend {
		font-weight: 600;
		padding: 0 4px;
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
		gap: 10px;
		align-items: end;
	}
	.wide {
		grid-column: span 2;
	}
	.row {
		display: flex;
		flex-wrap: wrap;
		align-items: end;
		gap: 8px;
		padding-bottom: 8px;
		border-bottom: 1px dashed var(--border);
	}
	.row label {
		flex: 1 1 140px;
	}
	.row label.inline {
		flex: 0 0 auto;
	}
	.probe {
		border: 0;
		padding: 0;
	}
	.warn {
		border-color: var(--warn);
	}
	.warn ul,
	.form-error ul {
		margin: 4px 0 0;
		padding-left: 18px;
	}
	details summary {
		cursor: pointer;
		font-weight: 600;
	}
	.app {
		display: grid;
		gap: 12px;
	}
</style>
