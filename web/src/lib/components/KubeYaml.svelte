<script lang="ts">
	import { onMount } from 'svelte';
	import CodeEditor from '#lib/editor/CodeEditor.svelte';
	import ErrorState from './ErrorState.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { kube, presentable } from '#lib/api/kube.ts';
	import { toYaml } from '#lib/workers/yaml-client.ts';

	/** Read-only YAML of a Kubernetes object (managed fields dropped, Secret data masked until revealed). */
	let { env, path, height = '100%' }: { env: number; path: string; height?: string } = $props();

	let obj = $state<unknown>(null);
	let yaml = $state('');
	let error = $state<ApiError | null>(null);
	let reveal = $state(false);
	const isSecret = $derived((obj as { kind?: string } | null)?.kind === 'Secret');

	async function load() {
		const r = await kube(env).get(path);
		if (r.ok) {
			obj = r.data;
			error = null;
		} else error = r.error;
	}

	onMount(() => void load());

	$effect(() => {
		const o = obj;
		const show = reveal;
		if (o) void toYaml(presentable($state.snapshot(o), show)).then((y) => (yaml = y));
	});
</script>

{#if error}
	<ErrorState {error} onretry={load} />
{:else}
	<div class="bar btn-row">
		<button class="btn small" type="button" onclick={load}>Reload</button>
		{#if isSecret}
			<button class="btn small" type="button" onclick={() => (reveal = !reveal)}>{reveal ? 'Mask values' : 'Reveal values (base64)'}</button>
		{/if}
		<span class="muted mono">{path}</span>
	</div>
	<div class="yaml">
		<CodeEditor value={yaml} readonly label="Object YAML" {height} />
	</div>
{/if}

<style>
	.bar {
		margin-bottom: 8px;
	}
	.yaml {
		flex: 1;
		min-height: 300px;
		display: flex;
		flex-direction: column;
	}
	.yaml :global(.editor) {
		flex: 1;
		resize: none;
	}
</style>
