<script lang="ts">
	import Modal from '#lib/components/Modal.svelte';
	import CodeEditor from '#lib/editor/CodeEditor.svelte';
	import type { HelmRelease } from '#lib/api/helm.ts';

	/** Rendered result of a dry run: notes and manifests. */
	let { open = $bindable(), result }: { open: boolean; result: HelmRelease | null } = $props();
</script>

<Modal bind:open title="Dry run: {result?.name ?? ''}" wide>
	{#if result}
		<p class="muted">Nothing was changed. The server rendered the chart and validated it against the cluster.</p>
		{#if result.info?.notes}
			<h3>Notes</h3>
			<pre class="json">{result.info.notes}</pre>
		{/if}
		<h3>Manifests</h3>
		<CodeEditor value={result.manifest ?? ''} readonly label="Rendered manifests" height="420px" />
	{/if}
</Modal>

<style>
	h3 {
		margin: 12px 0 6px;
		font-size: 13px;
	}
	pre.json {
		max-height: 200px;
	}
</style>
