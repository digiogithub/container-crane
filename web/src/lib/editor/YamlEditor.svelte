<script lang="ts">
	import CodeEditor from './CodeEditor.svelte';
	import { validateYaml, type YamlReport } from '#lib/workers/yaml-client.ts';

	/** CodeEditor with live YAML validation in the worker; `valid` mirrors the last report. */
	interface Props {
		value: string;
		valid?: boolean;
		label?: string;
		height?: string;
	}
	let { value = $bindable(''), valid = $bindable(true), label, height }: Props = $props();
	let report = $state<YamlReport | null>(null);

	$effect(() => {
		const text = value;
		if (!text.trim()) {
			report = null;
			valid = false;
			return;
		}
		const t = setTimeout(async () => {
			const r = await validateYaml(text);
			if (text !== value) return;
			report = r;
			valid = r.ok;
		}, 250);
		return () => clearTimeout(t);
	});

	const message = $derived.by(() => {
		if (!report) return '';
		if (report.ok) return `Valid YAML · ${report.documents} document${report.documents === 1 ? '' : 's'}`;
		const d = report.diagnostics[0];
		return d ? `Line ${d.line}, column ${d.column}: ${d.message}` : 'Invalid YAML';
	});
</script>

<CodeEditor bind:value {label} {height} />
<p class="status" class:bad={report && !report.ok} aria-live="polite">{message}</p>

<style>
	.status {
		margin: 4px 0 0;
		min-height: 1.4em;
		font-size: 12px;
		color: var(--fg-muted);
	}
	.bad {
		color: var(--danger);
	}
</style>
