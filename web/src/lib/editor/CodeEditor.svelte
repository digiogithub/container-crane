<script lang="ts">
	import { onMount } from 'svelte';
	import type { EditorHandle } from './codemirror.ts';

	/**
	 * YAML editor: CodeMirror 6, lazy-loaded. Until it loads (or if it fails) a plain
	 * textarea keeps the field usable.
	 */
	interface Props {
		value: string;
		readonly?: boolean;
		label?: string;
		/** CSS height of the editor. */
		height?: string;
		/** Syntax highlighting: YAML (default) or none. */
		language?: 'yaml' | 'plain';
	}
	let { value = $bindable(''), readonly = false, label = 'YAML editor', height = '360px', language = 'yaml' }: Props = $props();

	let host: HTMLDivElement;
	let handle: EditorHandle | null = null;
	let loaded = $state(false);

	onMount(() => {
		let disposed = false;
		import('./codemirror.ts')
			.then(({ createEditor }) => {
				if (disposed) return;
				handle = createEditor(host, value, { readOnly: readonly, label, language, onChange: (text) => (value = text) });
				// Lets tests and automation set the content: element.craneEditor.setValue(text).
				(host as HTMLDivElement & { craneEditor?: EditorHandle }).craneEditor = handle;
				loaded = true;
			})
			.catch(() => {
				// keep the textarea fallback
			});
		return () => {
			disposed = true;
			handle?.destroy();
		};
	});

	// Push external changes (e.g. a file loaded from the server) into the editor.
	$effect(() => {
		const v = value;
		handle?.setValue(v);
	});
</script>

<div class="editor" style:height>
	<div class="cm" bind:this={host} hidden={!loaded} data-code-editor></div>
	{#if !loaded}
		<textarea class="input fallback" bind:value {readonly} spellcheck="false" aria-label={label}></textarea>
	{/if}
</div>

<style>
	.editor {
		display: flex;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		overflow: hidden;
		resize: vertical;
		min-height: 160px;
	}
	.cm {
		flex: 1;
		min-width: 0;
	}
	.cm[hidden] {
		display: none;
	}
	.fallback {
		flex: 1;
		border: 0;
		border-radius: 0;
		resize: none;
	}
</style>
