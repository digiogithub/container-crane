<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import EnvVarsEditor from '#lib/components/EnvVarsEditor.svelte';
	import KeyValueEditor from '#lib/components/KeyValueEditor.svelte';
	import { docker, type ContainerInspect, type PullProgress } from '#lib/api/docker.ts';
	import { streamJson } from '#lib/api/stream.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import {
		applyQueryPrefill,
		buildContainerCreate,
		emptyContainerForm,
		formFromInspect,
		LOG_DRIVERS,
		PROTOCOLS,
		replacedName,
		RESTART_POLICIES,
		type ImageDefaults,
		type InspectForForm
	} from '#lib/container-create.ts';

	const env = envs.selectedId!;
	const api = docker(env);
	const BUILTIN = ['bridge', 'host', 'none'];

	const fromId = page.url.searchParams.get('from');
	const mode: 'create' | 'duplicate' | 'edit' = fromId ? (page.url.searchParams.get('mode') === 'edit' ? 'edit' : 'duplicate') : 'create';

	let form = $state(emptyContainerForm());
	let notes = $state<string[]>([]);
	let problems = $state<string[]>([]);
	let loadError = $state<string | null>(null);
	let loading = $state(!!fromId);
	let original = $state<{ id: string; name: string } | null>(null);

	let imageTags = $state<string[]>([]);
	let volumeNames = $state<string[]>([]);
	let networkNames = $state<string[]>([]);

	let busy = $state(false);
	let stepText = $state('');
	let pullLines = $state<string[]>([]);
	let pullLayers = $state<Record<string, string>>({});
	let pulling = $state(false);
	let ctrl: AbortController | null = null;

	const networkOptions = $derived([...new Set([...BUILTIN, ...networkNames, ...(form.network ? [form.network] : [])])]);
	const userNetwork = $derived(!!form.network && !BUILTIN.includes(form.network) && !form.network.startsWith('container:'));
	const title = $derived(mode === 'edit' ? `Edit ${original?.name ?? 'container'}` : mode === 'duplicate' ? `Duplicate ${original?.name ?? 'container'}` : 'Add container');

	onMount(() => {
		// Pre-fill from links and app templates (`?image=&env=&port=…`).
		if (!fromId) {
			const ignored = applyQueryPrefill(form, page.url.searchParams);
			if (ignored.length) notes = [...notes, `Not applied: ${ignored.join(', ')}.`];
		}
		void api.images({ quiet: true }).then((r) => {
			if (r.ok) imageTags = [...new Set((r.data ?? []).flatMap((i) => i.RepoTags ?? []).filter((t) => t !== '<none>:<none>'))].sort();
		});
		void api.volumes({ quiet: true }).then((r) => {
			if (r.ok) volumeNames = (r.data?.Volumes ?? []).map((v) => v.Name).sort();
		});
		void api.networks({ quiet: true }).then((r) => {
			if (r.ok) networkNames = (r.data ?? []).map((n) => n.Name).filter((n) => !BUILTIN.includes(n)).sort();
		});
		if (fromId) void prefill(fromId);
		return () => ctrl?.abort();
	});

	async function prefill(id: string) {
		const r = await api.inspect(id);
		loading = false;
		if (!r.ok) return void (loadError = `Could not read the container: ${r.error.text}`);
		const c = r.data as ContainerInspect & InspectForForm;
		original = { id: c.Id, name: c.Name.replace(/^\//, '') };
		// The image defaults let the form keep only what the container overrides.
		const img = await api.inspectImage(c.Config.Image);
		const defaults = img.ok ? ((img.data?.Config ?? null) as ImageDefaults | null) : null;
		const result = formFromInspect(c, mode === 'edit' ? 'edit' : 'duplicate', defaults);
		form = result.form;
		notes = defaults ? result.notes : [...result.notes, 'The image could not be inspected: its defaults (command, environment) are copied as explicit values.'];
	}

	async function pull(ref: string): Promise<boolean> {
		stepText = `Pulling ${ref}…`;
		pullLines = [];
		pullLayers = {};
		ctrl = new AbortController();
		pulling = true;
		let error: string | null = null;
		const r = await streamJson<PullProgress>(
			'POST',
			api.pullPath(ref),
			(p) => {
				if (p.error || p.errorDetail) error = p.errorDetail?.message ?? p.error ?? 'Pull failed';
				else if (p.id && p.status && !p.status.startsWith('Pulling from')) pullLayers = { ...pullLayers, [p.id]: `${p.status}${p.progress ? ` ${p.progress}` : ''}` };
				else if (p.status) pullLines = [...pullLines, p.status];
			},
			{ signal: ctrl.signal, timeout: 60_000 }
		);
		pulling = false;
		if (!r.ok) error ??= r.error.text;
		else if (r.data !== 'end') error ??= r.data === 'aborted' ? 'Pull cancelled.' : 'Connection lost during the pull.';
		if (error) problems = [`Pull failed: ${error}`];
		return !error;
	}

	interface Original {
		id: string;
		name: string;
		running: boolean;
		renamedTo?: string;
	}

	/** Puts the original back after a failed replacement. */
	async function restore(o: Original) {
		const failures: string[] = [];
		if (o.renamedTo) {
			const r = await api.rename(o.id, o.name);
			if (!r.ok) failures.push(`could not rename it back to ${o.name} (${r.error.text})`);
		}
		if (o.running) {
			const r = await api.action(o.id, 'start');
			if (!r.ok) failures.push(`could not start it again (${r.error.text})`);
		}
		problems = [...problems, failures.length ? `The original container was not fully restored: ${failures.join('; ')}.` : 'The original container was restored.'];
	}

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		const req = buildContainerCreate(form);
		problems = req.problems;
		if (problems.length || !req.body) return;
		busy = true;
		try {
			if (form.alwaysPull && !(await pull(form.image.trim()))) return;
			let orig: Original | null = null;
			if (mode === 'edit' && original) {
				stepText = 'Preparing the original container…';
				const cur = await api.inspect(original.id);
				if (!cur.ok) return void (problems = [`Could not read the original container: ${cur.error.text}`]);
				orig = { id: cur.data.Id, name: cur.data.Name.replace(/^\//, ''), running: cur.data.State.Running };
				if (orig.running) {
					stepText = `Stopping ${orig.name}…`;
					const r = await api.action(orig.id, 'stop');
					if (!r.ok) return void (problems = [`Could not stop the original container: ${r.error.text}`]);
				}
				if (req.name === orig.name) {
					const tmp = replacedName(orig.name);
					stepText = `Renaming ${orig.name} to ${tmp}…`;
					const r = await api.rename(orig.id, tmp);
					if (!r.ok) {
						problems = [`Could not rename the original container: ${r.error.text}`];
						return void (await restore(orig));
					}
					orig.renamedTo = tmp;
				}
			}
			stepText = 'Creating the container…';
			const created = await api.createContainer(req.name, req.body);
			if (!created.ok) {
				problems = [`Create failed: ${created.error.text}`];
				if (orig) await restore(orig);
				return;
			}
			const id = created.data.Id;
			for (const w of created.data.Warnings ?? []) toasts.warn(w);
			let startError: string | null = null;
			if (form.start) {
				stepText = 'Starting…';
				const s = await api.action(id, 'start', { quiet: true });
				if (!s.ok) startError = s.error.text;
			}
			const label = req.name || id.slice(0, 12);
			if (orig) {
				const kept = orig.renamedTo ?? orig.name;
				const answer = await confirmer.ask({
					title: 'Remove the original container?',
					message: `${label} was created${startError ? ` but did not start (${startError})` : form.start ? ' and started' : ''}. Remove the original container “${kept}” now? Its volumes are kept. If you keep it, it stays stopped${orig.renamedTo ? ` under the name ${kept}` : ''}.`,
					confirmLabel: 'Remove original',
					danger: true
				});
				if (answer.confirmed) {
					const r = await api.remove(orig.id, false, false);
					if (r.ok) toasts.success(`Original container ${kept} removed.`);
				} else toasts.info(`Original container kept as ${kept} (stopped).`);
			}
			if (startError) toasts.error(`${label} was created but did not start: ${startError}`);
			else toasts.success(`Container ${label} ${form.start ? 'created and started' : 'created'}.`);
			void goto(`/docker/containers/${id}`);
		} finally {
			busy = false;
			stepText = '';
		}
	}

	const addPort = () => (form.ports = [...form.ports, { hostIp: '', hostPort: '', containerPort: '', protocol: 'tcp' }]);
	const addMount = (type: 'volume' | 'bind') => (form.mounts = [...form.mounts, { type, source: '', target: '', readOnly: false }]);
</script>

<svelte:head><title>{title} · Containers · container-crane</title></svelte:head>

<div class="page-header">
	<h1><a class="crumb" href="/docker/containers">Containers</a> / {title}</h1>
</div>

{#if loading}
	<p class="muted">Loading the container…</p>
{:else if loadError}
	<p class="form-error" role="alert">{loadError}</p>
{:else}
	<form class="form" onsubmit={submit}>
		{#if mode === 'edit'}
			<div class="card note">
				<p>
					Editing creates a <strong>new container</strong> with these settings. The original is stopped first{form.name.trim() === original?.name
						? ' and renamed to free its name'
						: ''}; once the new one is created you choose whether to remove it. If creation fails, the original is restored.
				</p>
			</div>
		{/if}
		{#if notes.length}
			<div class="card note">
				<ul>
					{#each notes as n (n)}<li>{n}</li>{/each}
				</ul>
			</div>
		{/if}

		<section class="card section">
			<h2>General</h2>
			<div class="grid">
				<label>Name <span class="hint">Optional; letters, digits, _ . -</span><input class="input mono" bind:value={form.name} placeholder="my-container" /></label>
				<label
					>Image <span class="hint">name[:tag] or image ID</span>
					<input class="input mono" required bind:value={form.image} list="cc-images" placeholder="nginx:latest" />
					<datalist id="cc-images">{#each imageTags as t (t)}<option value={t}></option>{/each}</datalist>
				</label>
			</div>
			<div class="checks">
				<label class="inline"><input type="checkbox" bind:checked={form.alwaysPull} /> Always pull the image</label>
				<label class="inline"><input type="checkbox" bind:checked={form.start} /> Start after creating</label>
			</div>
		</section>

		<section class="card section">
			<h2>Command</h2>
			<div class="grid">
				<label class="wide">Command <span class="hint">Empty keeps the image default. Shell-style quoting or a JSON array.</span><input class="input mono" bind:value={form.command} placeholder={'sh -c "echo hello"'} /></label>
				<label class="wide">Entrypoint <span class="hint">Empty keeps the image default.</span><input class="input mono" bind:value={form.entrypoint} /></label>
				<label>Working directory<input class="input mono" bind:value={form.workingDir} placeholder="/app" /></label>
				<label>User <span class="hint">name, uid or uid:gid</span><input class="input mono" bind:value={form.user} /></label>
			</div>
			<div class="checks">
				<label class="inline"><input type="checkbox" bind:checked={form.interactive} /> Interactive (keep stdin open)</label>
				<label class="inline"><input type="checkbox" bind:checked={form.tty} /> Allocate a TTY</label>
				<label class="inline"><input type="checkbox" bind:checked={form.init} /> Run an init process</label>
				<label class="inline"><input type="checkbox" bind:checked={form.privileged} /> Privileged</label>
			</div>
		</section>

		<section class="card section">
			<h2>Ports</h2>
			{#each form.ports as p, i (i)}
				<div class="row ports">
					<input class="input mono" aria-label="Port {i + 1} host IP" placeholder="host IP (all)" bind:value={p.hostIp} />
					<input class="input mono" aria-label="Port {i + 1} host port" placeholder="host port (random)" bind:value={p.hostPort} />
					<span class="arrow" aria-hidden="true">→</span>
					<input class="input mono" aria-label="Port {i + 1} container port" placeholder="container port" bind:value={p.containerPort} />
					<select class="input" aria-label="Port {i + 1} protocol" bind:value={p.protocol}>
						{#each PROTOCOLS as proto (proto)}<option value={proto}>{proto}</option>{/each}
					</select>
					<button class="btn small" type="button" aria-label="Remove port {i + 1}" onclick={() => (form.ports = form.ports.filter((_, j) => j !== i))}>Remove</button>
				</div>
			{/each}
			<div class="btn-row">
				<button class="btn small" type="button" onclick={addPort}>Add port mapping</button>
				<label class="inline plain"><input type="checkbox" bind:checked={form.publishAll} /> Publish all exposed ports to random host ports</label>
			</div>
		</section>

		<section class="card section">
			<h2>Volumes</h2>
			{#each form.mounts as m, i (i)}
				<div class="row mounts">
					<select class="input" aria-label="Volume {i + 1} type" bind:value={m.type}>
						<option value="volume">Volume</option>
						<option value="bind">Bind</option>
					</select>
					{#if m.type === 'volume'}
						<input class="input mono" aria-label="Volume {i + 1} name" placeholder="volume name (empty: anonymous)" list="cc-volumes" bind:value={m.source} />
					{:else}
						<input class="input mono" aria-label="Volume {i + 1} host path" placeholder="/host/path" bind:value={m.source} />
					{/if}
					<span class="arrow" aria-hidden="true">→</span>
					<input class="input mono" aria-label="Volume {i + 1} container path" placeholder="/container/path" bind:value={m.target} />
					<label class="inline plain"><input type="checkbox" bind:checked={m.readOnly} /> Read-only</label>
					<button class="btn small" type="button" aria-label="Remove volume {i + 1}" onclick={() => (form.mounts = form.mounts.filter((_, j) => j !== i))}>Remove</button>
				</div>
			{/each}
			<datalist id="cc-volumes">{#each volumeNames as v (v)}<option value={v}></option>{/each}</datalist>
			<p class="hint">A named volume that does not exist yet is created. Bind paths are on the Docker host.</p>
			<div class="btn-row">
				<button class="btn small" type="button" onclick={() => addMount('volume')}>Add volume</button>
				<button class="btn small" type="button" onclick={() => addMount('bind')}>Add bind mount</button>
			</div>
		</section>

		<section class="card section">
			<h2>Network</h2>
			<div class="grid">
				<label
					>Network
					<select class="input" bind:value={form.network}>
						<option value="">Engine default (bridge)</option>
						{#each networkOptions as n (n)}<option value={n}>{n}</option>{/each}
					</select>
				</label>
				<label>IP address <span class="hint">User-defined networks only.</span><input class="input mono" bind:value={form.ipAddress} disabled={!userNetwork} placeholder="172.20.0.10" /></label>
				<label>Aliases <span class="hint">Comma separated; user-defined networks only.</span><input class="input mono" bind:value={form.aliases} disabled={!userNetwork} /></label>
				<label>Hostname<input class="input mono" bind:value={form.hostname} /></label>
				<label>Domain name<input class="input mono" bind:value={form.domainname} /></label>
				<label>DNS servers <span class="hint">Comma separated IPs.</span><input class="input mono" bind:value={form.dns} placeholder="1.1.1.1, 8.8.8.8" /></label>
				<label class="wide">Extra hosts <span class="hint">One host:ip per line (host-gateway allowed).</span><textarea class="input" rows="2" bind:value={form.extraHosts} placeholder="db.local:10.0.0.5"></textarea></label>
			</div>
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
			<h2>Restart policy and resources</h2>
			<div class="grid">
				<label
					>Restart policy
					<select class="input" bind:value={form.restart}>
						{#each RESTART_POLICIES as r (r)}<option value={r}>{r}</option>{/each}
					</select>
				</label>
				{#if form.restart === 'on-failure'}
					<label>Maximum retries <span class="hint">0 or empty: unlimited.</span><input class="input mono" inputmode="numeric" bind:value={form.maxRetries} /></label>
				{/if}
				<label>Memory limit <span class="hint">MB, or with unit (512m, 1.5g).</span><input class="input mono" bind:value={form.memory} placeholder="unlimited" /></label>
				<label>Memory reservation <span class="hint">Soft limit, MB.</span><input class="input mono" bind:value={form.memoryReservation} /></label>
				<label>CPU limit <span class="hint">Number of CPUs, e.g. 0.5.</span><input class="input mono" inputmode="decimal" bind:value={form.cpus} placeholder="unlimited" /></label>
				<label>CPU shares <span class="hint">Relative weight (default 1024).</span><input class="input mono" inputmode="numeric" bind:value={form.cpuShares} /></label>
			</div>
		</section>

		<details class="card section">
			<summary>Capabilities, devices and logging</summary>
			<div class="grid">
				<label>Add capabilities <span class="hint">e.g. NET_ADMIN, SYS_TIME</span><input class="input mono" bind:value={form.capAdd} /></label>
				<label>Drop capabilities <span class="hint">e.g. MKNOD, or ALL</span><input class="input mono" bind:value={form.capDrop} /></label>
				<label class="wide">Devices <span class="hint">One /dev/host[:/dev/container][:rwm] per line.</span><textarea class="input" rows="2" bind:value={form.devices} placeholder="/dev/fuse"></textarea></label>
				<label
					>Logging driver
					<select class="input" bind:value={form.logDriver}>
						<option value="">Engine default</option>
						{#each LOG_DRIVERS as d (d)}<option value={d}>{d}</option>{/each}
						{#if form.logDriver && !LOG_DRIVERS.includes(form.logDriver)}<option value={form.logDriver}>{form.logDriver}</option>{/if}
					</select>
				</label>
			</div>
			{#if form.logDriver}
				<p class="label">Log options</p>
				<KeyValueEditor bind:rows={form.logOptions} noun="option" keyPlaceholder="max-size" valuePlaceholder="10m" />
			{/if}
		</details>

		{#if pullLines.length || Object.keys(pullLayers).length}
			<div class="progress mono" aria-live="polite">
				{#each Object.entries(pullLayers) as [id, text] (id)}<div><span class="muted">{id}</span> {text}</div>{/each}
				{#each pullLines as line, i (i)}<div>{line}</div>{/each}
			</div>
		{/if}
		{#each problems as p (p)}<p class="form-error" role="alert">{p}</p>{/each}
		<div class="btn-row actions">
			<button class="btn primary" type="submit" disabled={busy}>{busy ? 'Working…' : mode === 'edit' ? 'Replace container' : 'Create container'}</button>
			{#if pulling}<button class="btn" type="button" onclick={() => ctrl?.abort()}>Cancel pull</button>{/if}
			<a class="btn" href={original ? `/docker/containers/${original.id}` : '/docker/containers'}>Cancel</a>
			{#if stepText}<span class="muted">{stepText}</span>{/if}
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
	.section h2,
	.section summary {
		margin: 0;
		font-size: 15px;
		font-weight: 600;
	}
	details.section summary {
		cursor: pointer;
	}
	details.section[open] {
		gap: 10px;
	}
	.note p,
	.note ul {
		margin: 0;
	}
	.note ul {
		padding-left: 18px;
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
		gap: 12px;
	}
	.wide {
		grid-column: 1 / -1;
	}
	.checks {
		display: flex;
		flex-wrap: wrap;
		gap: 8px 16px;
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
		grid-template-columns: minmax(100px, 1fr) minmax(110px, 1fr) auto minmax(110px, 1fr) 80px auto;
	}
	.mounts {
		grid-template-columns: 100px minmax(160px, 2fr) auto minmax(160px, 2fr) auto auto;
	}
	.arrow {
		color: var(--fg-muted);
	}
	.label {
		margin: 0;
		font-weight: 600;
		font-size: 13px;
	}
	.hint {
		margin: 0;
	}
	a.btn {
		text-decoration: none;
		color: var(--fg);
	}
	.progress {
		max-height: 220px;
		overflow: auto;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg-muted);
		white-space: pre-wrap;
		font-size: 12.5px;
	}
	.actions {
		position: sticky;
		bottom: 0;
		padding: 10px 0;
		background: var(--bg);
	}
</style>
