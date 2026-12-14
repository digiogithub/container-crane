<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import ManifestReview from '#lib/components/ManifestReview.svelte';
	import YamlEditor from '#lib/editor/YamlEditor.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import type { StepResult } from '#lib/api/kube-apply.ts';
	import { kube } from '#lib/api/kube.ts';
	import type { KubeObject, PlanItem } from '#lib/kube-app.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { parseYamlDocuments } from '#lib/workers/diff-client.ts';
	import { toYaml } from '#lib/workers/yaml-client.ts';

	/**
	 * Edits one object as YAML: the edit is checked with the server's dry run and shown
	 * as a diff against the live object before it replaces it (PUT; the
	 * resourceVersion in the text makes a concurrent change fail instead of being lost).
	 */
	let { env, path, ondone }: { env: number; path: string; ondone: (changed: boolean) => void } = $props();

	let original = $state<KubeObject | null>(null);
	let text = $state('');
	let valid = $state(true);
	let error = $state<ApiError | null>(null);
	let problem = $state<string | null>(null);
	let plan = $state<PlanItem[] | null>(null);

	async function load() {
		const r = await kube(env).get<KubeObject & { status?: unknown; metadata: { managedFields?: unknown } }>(path);
		if (!r.ok) return void (error = r.error);
		const o = structuredClone(r.data);
		delete o.metadata.managedFields;
		delete o.status;
		original = o;
		text = await toYaml(o);
	}

	onMount(() => void load());

	async function review() {
		problem = null;
		if (!original) return;
		let docs: unknown[];
		try {
			docs = await parseYamlDocuments(text);
		} catch (e) {
			return void (problem = `Invalid YAML: ${e instanceof Error ? e.message : String(e)}`);
		}
		if (docs.length !== 1 || !docs[0] || typeof docs[0] !== 'object') return void (problem = 'The text must hold exactly one object.');
		const o = docs[0] as KubeObject;
		const same = o.kind === original.kind && o.apiVersion === original.apiVersion && o.metadata?.name === original.metadata.name && (o.metadata?.namespace ?? '') === (original.metadata.namespace ?? '');
		if (!same) return void (problem = 'The kind, API version, name and namespace cannot change here; create a new object instead.');
		plan = [{ action: 'replace', kind: o.kind, name: o.metadata.name, namespace: o.metadata.namespace ?? '', path, object: o }];
	}

	function applied(results: StepResult[]) {
		if (results.some((r) => r.error)) return;
		toasts.success(`${original?.kind} ${original?.metadata.name} updated.`);
		ondone(true);
	}
</script>

{#if error}
	<ErrorState {error} onretry={load} />
{:else if plan}
	<ManifestReview {env} items={plan} namespace={original?.metadata.namespace || 'default'} applyLabel="Apply changes" onapplied={applied} oncancel={() => (plan = null)} />
{:else}
	<div class="edit">
		<YamlEditor bind:value={text} bind:valid label="Object YAML (editable)" height="480px" />
		{#if problem}<p class="form-error" role="alert">{problem}</p>{/if}
		<div class="btn-row">
			<button class="btn primary" type="button" disabled={!valid || !original} onclick={review}>Review changes</button>
			<button class="btn" type="button" onclick={() => ondone(false)}>Cancel</button>
		</div>
	</div>
{/if}

<style>
	.edit {
		display: grid;
		gap: 8px;
	}
</style>
