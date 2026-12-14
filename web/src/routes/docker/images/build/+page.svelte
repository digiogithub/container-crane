<script lang="ts">
	import { onMount, tick } from 'svelte';
	import CodeEditor from '#lib/editor/CodeEditor.svelte';
	import KeyValueEditor from '#lib/components/KeyValueEditor.svelte';
	import { docker } from '#lib/api/docker.ts';
	import { streamJson } from '#lib/api/stream.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { shortId } from '#lib/format.ts';
	import { createTarBlob, textEntry, type TarEntry } from '#lib/tar.ts';
	import { buildEvent, buildProblems, buildQuery, builtIdFromLog, DOCKERFILE_TEMPLATE, emptyBuildOptions, type BuildMessage } from '#lib/image-build.ts';

	type Source = 'editor' | 'upload' | 'url';
	interface ContextFile {
		path: string;
		file: File;
	}

	const env = envs.selectedId!;
	const api = docker(env);
	const ARCHIVE = /\.(tar|tar\.gz|tgz|tar\.bz2|tbz2?|tar\.xz|txz)$/i;
	const MAX_LOG = 500_000;

	let source = $state<Source>('editor');
	let opts = $state(emptyBuildOptions());
	let dockerfile = $state(DOCKERFILE_TEMPLATE);
	let files = $state<ContextFile[]>([]);
	let problems = $state<string[]>([]);

	let building = $state(false);
	let log = $state('');
	let layers = $state<Record<string, string>>({});
	let buildError = $state<string | null>(null);
	let imageId = $state<string | null>(null);
	let logEl = $state<HTMLPreElement | null>(null);
	let ctrl: AbortController | null = null;

	onMount(() => () => ctrl?.abort());

	/** A single archive file is sent as the context unchanged (the Engine decompresses it). */
	const archive = $derived(source === 'upload' && files.length === 1 && ARCHIVE.test(files[0]!.file.name) ? files[0]!.file : null);
	const tags = $derived(opts.tags.map((t) => t.trim()).filter(Boolean));

	function addFiles(list: FileList | null, folder: boolean) {
		if (!list) return;
		const added: ContextFile[] = [...list].map((file) => {
			// A picked folder gives "folder/sub/file": its own name is not part of the context.
			const rel = folder && file.webkitRelativePath ? file.webkitRelativePath.split('/').slice(1).join('/') : file.name;
			return { path: rel || file.name, file };
		});
		const byPath = new Map(files.map((f) => [f.path, f]));
		for (const f of added) byPath.set(f.path, f);
		files = [...byPath.values()].sort((a, b) => a.path.localeCompare(b.path));
	}

	function contextProblems(): string[] {
		if (source === 'editor') {
			if (!dockerfile.trim()) return ['The Dockerfile is empty.'];
			if (files.some((f) => f.path === 'Dockerfile')) return ['A context file is named “Dockerfile”: the editor content uses that name; rename or remove the file.'];
		}
		if (source === 'upload') {
			if (!files.length) return ['Choose a tar archive, files or a folder for the build context.'];
			if (!archive) {
				const df = opts.dockerfile?.trim() || 'Dockerfile';
				if (!files.some((f) => f.path === df)) return [`The context has no “${df}”: add it or set the Dockerfile path.`];
			}
		}
		return [];
	}

	function contextBlob(): Blob | undefined {
		if (source === 'url') return undefined;
		if (archive) return archive;
		const entries: TarEntry<Blob | Uint8Array>[] = files.map((f) => ({ name: f.path, size: f.file.size, body: f.file, mtime: f.file.lastModified / 1000 }));
		if (source === 'editor') entries.unshift(textEntry('Dockerfile', dockerfile));
		return createTarBlob(entries);
	}

	function appendLog(text: string) {
		log = (log + text).slice(-MAX_LOG);
		void tick().then(() => logEl?.scrollTo({ top: logEl.scrollHeight }));
	}

	async function build(e: SubmitEvent) {
		e.preventDefault();
		problems = [...buildProblems(opts, source), ...contextProblems()];
		if (problems.length) return;
		let body: Blob | undefined;
		try {
			body = contextBlob();
		} catch (err) {
			problems = [err instanceof Error ? err.message : String(err)];
			return;
		}
		building = true;
		buildError = null;
		imageId = null;
		log = '';
		layers = {};
		ctrl = new AbortController();
		if (body) appendLog(`Sending build context (${(body.size / 1024).toFixed(1)} KB)…\n`);
		const r = await streamJson<BuildMessage>(
			'POST',
			api.buildPath(buildQuery(opts, source)),
			(m) => {
				const ev = buildEvent(m);
				if (!ev) return;
				if (ev.kind === 'log') appendLog(ev.text);
				else if (ev.kind === 'progress') layers = { ...layers, [ev.id]: ev.text };
				else if (ev.kind === 'image') imageId = ev.id;
				else {
					buildError = ev.text;
					appendLog(`ERROR: ${ev.text}\n`);
				}
			},
			{ body, headers: body ? { 'Content-Type': 'application/x-tar' } : {}, timeout: 0, signal: ctrl.signal }
		);
		building = false;
		if (!r.ok) buildError ??= r.error.text;
		else if (r.data !== 'end' && !buildError) buildError = r.data === 'aborted' ? 'Build cancelled.' : 'Connection lost during the build.';
		imageId ??= builtIdFromLog(log);
		if (!buildError && !imageId) buildError = 'The build ended without producing an image.';
		if (!buildError) toasts.success(`Image ${tags[0] ?? shortId(imageId!)} built.`);
	}
</script>

<svelte:head><title>Build image · container-crane</title></svelte:head>

<div class="page-header">
	<h1><a class="crumb" href="/docker/images">Images</a> / Build</h1>
</div>

<form class="form card" onsubmit={build}>
	<div>
		<p class="label">Tags <span class="hint">name[:tag], e.g. registry.local:5000/team/app:1.0 (optional; untagged images get only an ID)</span></p>
		<div class="tags">
			{#each opts.tags as _, i (i)}
				<div class="tag-row">
					<input class="input mono" aria-label="Tag {i + 1}" placeholder="my-app:latest" bind:value={opts.tags[i]} disabled={building} />
					{#if opts.tags.length > 1}
						<button class="btn small" type="button" aria-label="Remove tag {i + 1}" onclick={() => (opts.tags = opts.tags.filter((_, j) => j !== i))}>Remove</button>
					{/if}
				</div>
			{/each}
			<div class="btn-row"><button class="btn small" type="button" onclick={() => (opts.tags = [...opts.tags, ''])}>Add tag</button></div>
		</div>
	</div>

	<fieldset class="source">
		<legend class="label">Build context</legend>
		<label class="inline"><input type="radio" name="source" value="editor" bind:group={source} /> Web editor</label>
		<label class="inline"><input type="radio" name="source" value="upload" bind:group={source} /> Upload</label>
		<label class="inline"><input type="radio" name="source" value="url" bind:group={source} /> URL</label>
	</fieldset>

	{#if source === 'editor'}
		<div>
			<p class="label">Dockerfile</p>
			<CodeEditor bind:value={dockerfile} language="plain" label="Dockerfile" height="320px" />
		</div>
	{:else if source === 'url'}
		<div class="grid">
			<label class="wide"
				>Remote URL <span class="hint">Git repository (optionally #ref:subdir) or tar archive URL; the Docker host fetches it.</span>
				<input class="input mono" bind:value={opts.remote} placeholder="https://github.com/org/repo.git#main" />
			</label>
		</div>
	{/if}

	{#if source !== 'url'}
		<div class="files">
			<p class="label">
				{source === 'editor' ? 'Context files' : 'Context'}
				<span class="hint"
					>{source === 'editor'
						? 'Optional files for COPY/ADD, placed at the context root (folders keep their layout).'
						: 'One tar archive (.tar, .tar.gz, .tar.xz… sent unchanged), or files / a folder packed in the browser. Packed files get mode 644: use an archive to keep executable bits.'}</span
				>
			</p>
			<div class="btn-row">
				<label class="btn small pick">Add files<input type="file" multiple onchange={(e) => addFiles(e.currentTarget.files, false)} /></label>
				<label class="btn small pick">Add folder<input type="file" webkitdirectory onchange={(e) => addFiles(e.currentTarget.files, true)} /></label>
				{#if files.length}<button class="btn small" type="button" onclick={() => (files = [])}>Clear</button>{/if}
			</div>
			{#if files.length}
				<ul class="file-list mono">
					{#each files as f (f.path)}
						<li>
							<span>{f.path}</span>
							<span class="muted">{(f.file.size / 1024).toFixed(1)} KB</span>
							<button class="btn small" type="button" aria-label="Remove {f.path}" onclick={() => (files = files.filter((x) => x !== f))}>Remove</button>
						</li>
					{/each}
				</ul>
				{#if archive}<p class="hint">Sent as a ready-made archive.</p>{/if}
			{/if}
		</div>
	{/if}

	<details>
		<summary>Build options</summary>
		<div class="options">
			<div class="grid">
				{#if source !== 'editor'}
					<label>Dockerfile path <span class="hint">Relative to the context (default Dockerfile).</span><input class="input mono" bind:value={opts.dockerfile} placeholder="Dockerfile" /></label>
				{/if}
				<label>Target stage <span class="hint">Multi-stage target (optional).</span><input class="input mono" bind:value={opts.target} /></label>
				<label>Platform <span class="hint">e.g. linux/amd64 (optional).</span><input class="input mono" bind:value={opts.platform} placeholder="linux/amd64" /></label>
			</div>
			<div class="checks">
				<label class="inline"><input type="checkbox" bind:checked={opts.noCache} /> Do not use the cache</label>
				<label class="inline"><input type="checkbox" bind:checked={opts.pull} /> Always pull base images</label>
			</div>
			<div>
				<p class="label">Build arguments</p>
				<KeyValueEditor bind:rows={opts.buildArgs} noun="argument" keyPlaceholder="ARG_NAME" />
			</div>
			<div>
				<p class="label">Labels</p>
				<KeyValueEditor bind:rows={opts.labels} noun="label" keyPlaceholder="org.opencontainers.image.version" />
			</div>
		</div>
	</details>

	{#each problems as p (p)}<p class="form-error" role="alert">{p}</p>{/each}
	<div class="btn-row">
		<button class="btn primary" type="submit" disabled={building}>{building ? 'Building…' : 'Build image'}</button>
		{#if building}
			<button class="btn" type="button" onclick={() => ctrl?.abort()}>Cancel</button>
		{:else}
			<a class="btn" href="/docker/images">Back to images</a>
		{/if}
	</div>
</form>

{#if log || building || buildError || imageId}
	<section class="card output" aria-live="polite">
		<div class="output-head">
			<h2>Output</h2>
			{#if building}<span class="muted">building…</span>{/if}
		</div>
		{#if Object.keys(layers).length}
			<div class="layers mono">
				{#each Object.entries(layers) as [id, text] (id)}<div><span class="muted">{id}</span> {text}</div>{/each}
			</div>
		{/if}
		<pre class="log mono" bind:this={logEl}>{log}</pre>
		{#if buildError}
			<p class="form-error" role="alert">Build failed: {buildError}</p>
		{:else if imageId && !building}
			<div class="success">
				<p>Built <span class="mono" title={imageId}>{shortId(imageId)}</span>{#if tags.length}, tagged <span class="mono">{tags.join(', ')}</span>{/if}.</p>
				<div class="btn-row">
					<a class="btn primary" href="/docker/containers/new?image={encodeURIComponent(tags[0] ?? imageId)}">Create a container from it</a>
					<a class="btn" href="/docker/images">Back to images</a>
				</div>
			</div>
		{/if}
	</section>
{/if}

<style>
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
	.label {
		margin: 0 0 6px;
		font-weight: 600;
		font-size: 13px;
	}
	.label .hint {
		font-weight: normal;
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
		gap: 12px;
	}
	.wide {
		grid-column: 1 / -1;
	}
	.tags {
		display: grid;
		gap: 6px;
		max-width: 640px;
	}
	.tag-row {
		display: grid;
		grid-template-columns: 1fr auto;
		gap: 6px;
	}
	fieldset {
		margin: 0;
		padding: 0;
		border: 0;
	}
	.source {
		display: flex;
		flex-wrap: wrap;
		gap: 6px 16px;
	}
	.source legend {
		float: left;
		margin-right: 8px;
	}
	.inline {
		display: flex;
		align-items: center;
		gap: 6px;
	}
	.checks {
		display: flex;
		flex-wrap: wrap;
		gap: 8px 16px;
	}
	.pick {
		position: relative;
		overflow: hidden;
		font-weight: normal !important;
		display: inline-flex !important;
	}
	.pick input {
		position: absolute;
		inset: 0;
		opacity: 0;
		cursor: pointer;
	}
	.file-list {
		list-style: none;
		margin: 8px 0 0;
		padding: 0;
		max-height: 220px;
		overflow: auto;
		border: 1px solid var(--border);
		border-radius: var(--radius);
	}
	.file-list li {
		display: grid;
		grid-template-columns: 1fr auto auto;
		gap: 10px;
		align-items: center;
		padding: 3px 8px;
		font-size: 12.5px;
	}
	.file-list li + li {
		border-top: 1px solid var(--border);
	}
	details summary {
		cursor: pointer;
		font-weight: 600;
		font-size: 13px;
	}
	.options {
		display: grid;
		gap: 12px;
		margin-top: 10px;
	}
	a.btn {
		text-decoration: none;
		color: var(--fg);
	}
	a.btn.primary {
		color: var(--accent-fg);
	}
	.output {
		margin-top: 16px;
		display: grid;
		gap: 10px;
	}
	.output-head {
		display: flex;
		align-items: baseline;
		gap: 10px;
	}
	.output h2 {
		margin: 0;
		font-size: 15px;
	}
	.layers,
	.log {
		margin: 0;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg-muted);
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		font-size: 12.5px;
	}
	.layers {
		max-height: 160px;
		overflow: auto;
	}
	.log {
		max-height: 420px;
		min-height: 80px;
		overflow: auto;
	}
	.success p {
		margin: 0 0 8px;
	}
</style>
