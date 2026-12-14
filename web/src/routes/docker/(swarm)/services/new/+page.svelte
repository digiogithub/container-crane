<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import EnvVarsEditor from '#lib/components/EnvVarsEditor.svelte';
	import KeyValueEditor from '#lib/components/KeyValueEditor.svelte';
	import { swarm, type Service } from '#lib/api/swarm.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { PROTOCOLS } from '#lib/container-create.ts';
	import { buildServiceSpec, emptyServiceForm, serviceFormFromSpec, unmanagedFields } from '#lib/swarm.ts';

	const env = envs.selectedId!;
	const api = swarm(env);
	const editId = page.url.searchParams.get('edit');

	let form = $state(emptyServiceForm());
	let original = $state<Service | null>(null);
	let loading = $state(!!editId);
	let loadError = $state<string | null>(null);
	let problems = $state<string[]>([]);
	let busy = $state(false);
	let networks = $state<string[]>([]);
	let volumes = $state<string[]>([]);

	const title = $derived(editId ? `Edit ${original?.Spec.Name ?? 'service'}` : 'Create service');
	const kept = $derived(original ? unmanagedFields(original.Spec) : []);
	// Networks the service uses that are not in the list (e.g. removed) stay selectable.
	const networkOptions = $derived([...new Set([...networks, ...form.networks])].sort());

	onMount(() => {
		void api.networks({ quiet: true }).then((r) => {
			if (r.ok) networks = (r.data ?? []).filter((n) => n.Scope === 'swarm' && n.Name !== 'ingress').map((n) => n.Name);
		});
		void api.volumes({ quiet: true }).then((r) => {
			if (r.ok) volumes = (r.data?.Volumes ?? []).map((v) => v.Name).sort();
		});
		if (editId)
			void api.service(editId).then((r) => {
				loading = false;
				if (!r.ok || !r.data) return void (loadError = r.ok ? 'Service not found.' : r.error.text);
				original = r.data;
				form = serviceFormFromSpec(r.data.Spec);
			});
	});

	function toggleNetwork(name: string, on: boolean) {
		form.networks = on ? [...form.networks, name] : form.networks.filter((n) => n !== name);
	}

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		const built = buildServiceSpec(form, original?.Spec);
		problems = built.problems;
		if (problems.length) return;
		busy = true;
		if (original) {
			const r = await api.updateService(original.ID, original.Version.Index, built.spec);
			busy = false;
			if (!r.ok) return void (problems = [r.error.text]);
			for (const w of r.data?.Warnings ?? []) toasts.warn(w);
			toasts.success(`Service ${built.spec.Name} updated.`);
			void goto(`/docker/services/${original.ID}`);
		} else {
			const r = await api.createService(built.spec);
			busy = false;
			if (!r.ok) return void (problems = [r.error.text]);
			for (const w of r.data?.Warnings ?? []) toasts.warn(w);
			toasts.success(`Service ${built.spec.Name} created.`);
			void goto(r.data?.ID ? `/docker/services/${r.data.ID}` : '/docker/services');
		}
	}

	const addPort = () => (form.ports = [...form.ports, { published: '', target: '', protocol: 'tcp', mode: 'ingress' }]);
	const addMount = (type: 'volume' | 'bind') => (form.mounts = [...form.mounts, { type, source: '', target: '', readOnly: false }]);
</script>

<svelte:head><title>{title} · Services · container-crane</title></svelte:head>

<div class="page-header">
	<h1><a class="crumb" href="/docker/services">Services</a> / {title}</h1>
</div>

{#if loading}
	<p class="muted">Loading the service…</p>
{:else if loadError}
	<p class="form-error" role="alert">{loadError}</p>
{:else}
	<form class="form" onsubmit={submit}>
		{#if original}
			<div class="card note">
				<p>Saving updates the service in place; Swarm replaces its tasks following the update settings below. You can roll back to the current configuration from the service page.</p>
				{#if kept.length}<p class="muted">Kept as they are (not editable here): {kept.join(', ')}.</p>{/if}
			</div>
		{/if}

		<section class="card section">
			<h2>General</h2>
			<div class="grid">
				<label
					>Name {#if original}<span class="hint">Services cannot be renamed.</span>{/if}
					<input class="input mono" required readonly={!!original} bind:value={form.name} placeholder="web" />
				</label>
				<label>Image <span class="hint">name[:tag]; nodes pull it themselves.</span><input class="input mono" required bind:value={form.image} placeholder="nginx:alpine" /></label>
				<label
					>Mode
					<select class="input" bind:value={form.mode} disabled={form.mode === 'other'}>
						<option value="replicated">Replicated</option>
						<option value="global">Global (one task per node)</option>
						{#if form.mode === 'other'}<option value="other">Job (kept)</option>{/if}
					</select>
				</label>
				{#if form.mode === 'replicated'}
					<label>Replicas<input class="input mono" inputmode="numeric" bind:value={form.replicas} /></label>
				{/if}
			</div>
		</section>

		<section class="card section">
			<h2>Command</h2>
			<div class="grid">
				<label class="wide">Command <span class="hint">Arguments; empty keeps the image default. Shell-style quoting or a JSON array.</span><input class="input mono" bind:value={form.command} /></label>
				<label class="wide">Entrypoint <span class="hint">Empty keeps the image default.</span><input class="input mono" bind:value={form.entrypoint} /></label>
				<label>Working directory<input class="input mono" bind:value={form.workingDir} placeholder="/app" /></label>
				<label>User <span class="hint">name, uid or uid:gid</span><input class="input mono" bind:value={form.user} /></label>
			</div>
		</section>

		<section class="card section">
			<h2>Ports</h2>
			{#each form.ports as p, i (i)}
				<div class="row ports">
					<input class="input mono" aria-label="Port {i + 1} published port" placeholder="published (assigned)" bind:value={p.published} />
					<span class="arrow" aria-hidden="true">→</span>
					<input class="input mono" aria-label="Port {i + 1} target port" placeholder="target port" bind:value={p.target} />
					<select class="input" aria-label="Port {i + 1} protocol" bind:value={p.protocol}>
						{#each PROTOCOLS as proto (proto)}<option value={proto}>{proto}</option>{/each}
					</select>
					<select class="input" aria-label="Port {i + 1} publish mode" bind:value={p.mode}>
						<option value="ingress">ingress (routing mesh)</option>
						<option value="host">host (node only)</option>
					</select>
					<button class="btn small" type="button" aria-label="Remove port {i + 1}" onclick={() => (form.ports = form.ports.filter((_, j) => j !== i))}>Remove</button>
				</div>
			{/each}
			<div class="btn-row"><button class="btn small" type="button" onclick={addPort}>Add port</button></div>
		</section>

		<section class="card section">
			<h2>Mounts</h2>
			{#each form.mounts as m, i (i)}
				<div class="row mounts">
					<select class="input" aria-label="Mount {i + 1} type" bind:value={m.type}>
						<option value="volume">Volume</option>
						<option value="bind">Bind</option>
					</select>
					{#if m.type === 'volume'}
						<input class="input mono" aria-label="Mount {i + 1} volume name" placeholder="volume name (empty: anonymous)" list="svc-volumes" bind:value={m.source} />
					{:else}
						<input class="input mono" aria-label="Mount {i + 1} host path" placeholder="/host/path" bind:value={m.source} />
					{/if}
					<span class="arrow" aria-hidden="true">→</span>
					<input class="input mono" aria-label="Mount {i + 1} container path" placeholder="/container/path" bind:value={m.target} />
					<label class="inline plain"><input type="checkbox" bind:checked={m.readOnly} /> Read-only</label>
					<button class="btn small" type="button" aria-label="Remove mount {i + 1}" onclick={() => (form.mounts = form.mounts.filter((_, j) => j !== i))}>Remove</button>
				</div>
			{/each}
			<datalist id="svc-volumes">{#each volumes as v (v)}<option value={v}></option>{/each}</datalist>
			<p class="hint">Volumes are local to each node that runs a task (created there when missing). Bind paths must exist on those nodes.</p>
			<div class="btn-row">
				<button class="btn small" type="button" onclick={() => addMount('volume')}>Add volume</button>
				<button class="btn small" type="button" onclick={() => addMount('bind')}>Add bind mount</button>
			</div>
		</section>

		<section class="card section">
			<h2>Networks and placement</h2>
			<fieldset class="nets">
				<legend class="label">Overlay networks</legend>
				{#each networkOptions as n (n)}
					<label class="inline plain"><input type="checkbox" checked={form.networks.includes(n)} onchange={(e) => toggleNetwork(n, e.currentTarget.checked)} /> {n}</label>
				{:else}
					<p class="muted">No overlay network; create one with the swarm scope under <a href="/docker/networks">Networks</a> (driver overlay).</p>
				{/each}
			</fieldset>
			<label
				>Placement constraints <span class="hint">One per line, e.g. node.role==worker or node.labels.zone==a.</span>
				<textarea class="input mono" rows="3" bind:value={form.constraints}></textarea>
			</label>
		</section>

		<section class="card section">
			<h2>Environment</h2>
			<EnvVarsEditor bind:vars={form.env} />
		</section>

		<section class="card section">
			<h2>Labels</h2>
			<KeyValueEditor bind:rows={form.labels} noun="label" keyPlaceholder="com.example.team" />
		</section>

		<section class="card section">
			<h2>Restart policy</h2>
			<div class="grid">
				<label
					>Restart
					<select class="input" bind:value={form.restartCondition}>
						<option value="any">Always (any)</option>
						<option value="on-failure">On failure</option>
						<option value="none">Never</option>
					</select>
				</label>
				<label>Delay <span class="hint">e.g. 5s</span><input class="input mono" bind:value={form.restartDelay} /></label>
				<label>Maximum attempts <span class="hint">Empty: unlimited.</span><input class="input mono" inputmode="numeric" bind:value={form.restartMaxAttempts} /></label>
				<label>Window <span class="hint">Time to decide a restart worked.</span><input class="input mono" bind:value={form.restartWindow} /></label>
			</div>
		</section>

		<section class="card section">
			<h2>Update settings</h2>
			<div class="grid">
				<label>Parallelism <span class="hint">Tasks updated at once (0: all).</span><input class="input mono" inputmode="numeric" bind:value={form.updateParallelism} /></label>
				<label>Delay <span class="hint">Between batches, e.g. 10s.</span><input class="input mono" bind:value={form.updateDelay} /></label>
				<label
					>Order
					<select class="input" bind:value={form.updateOrder}>
						<option value="stop-first">Stop first</option>
						<option value="start-first">Start first</option>
					</select>
				</label>
				<label
					>On failure
					<select class="input" bind:value={form.updateFailureAction}>
						<option value="pause">Pause</option>
						<option value="continue">Continue</option>
						<option value="rollback">Roll back</option>
					</select>
				</label>
			</div>
		</section>

		<section class="card section">
			<h2>Resources</h2>
			<div class="grid">
				<label>CPU limit <span class="hint">CPUs, e.g. 0.5.</span><input class="input mono" inputmode="decimal" bind:value={form.limitCpus} placeholder="unlimited" /></label>
				<label>Memory limit <span class="hint">MB, or with unit (512m, 1g).</span><input class="input mono" bind:value={form.limitMemory} placeholder="unlimited" /></label>
				<label>CPU reservation<input class="input mono" inputmode="decimal" bind:value={form.reserveCpus} /></label>
				<label>Memory reservation<input class="input mono" bind:value={form.reserveMemory} /></label>
			</div>
		</section>

		{#each problems as p (p)}<p class="form-error" role="alert">{p}</p>{/each}
		<div class="btn-row actions">
			<button class="btn primary" type="submit" disabled={busy}>{busy ? 'Saving…' : original ? 'Update service' : 'Create service'}</button>
			<a class="btn" href={original ? `/docker/services/${original.ID}` : '/docker/services'}>Cancel</a>
		</div>
	</form>
{/if}

<style>
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
	.section {
		display: grid;
		gap: 10px;
	}
	.section h2 {
		margin: 0;
		font-size: 15px;
		font-weight: 600;
	}
	.note p {
		margin: 0;
	}
	.note p + p {
		margin-top: 6px;
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
		gap: 12px;
	}
	.wide {
		grid-column: 1 / -1;
	}
	.inline {
		display: flex;
		align-items: center;
		gap: 6px;
	}
	.form label.plain {
		font-weight: normal;
		display: flex;
	}
	.row {
		display: grid;
		gap: 6px;
		align-items: center;
	}
	.ports {
		grid-template-columns: minmax(110px, 1fr) auto minmax(110px, 1fr) 80px minmax(150px, 1fr) auto;
	}
	.mounts {
		grid-template-columns: 100px minmax(160px, 2fr) auto minmax(160px, 2fr) auto auto;
	}
	.arrow {
		color: var(--fg-muted);
	}
	fieldset {
		margin: 0;
		padding: 0;
		border: 0;
		display: flex;
		flex-wrap: wrap;
		gap: 6px 16px;
	}
	.label {
		margin: 0 0 6px;
		font-weight: 600;
		font-size: 13px;
		width: 100%;
	}
	.hint {
		margin: 0;
	}
	a.btn {
		text-decoration: none;
		color: var(--fg);
	}
	.actions {
		position: sticky;
		bottom: 0;
		padding: 10px 0;
		background: var(--bg);
	}
</style>
