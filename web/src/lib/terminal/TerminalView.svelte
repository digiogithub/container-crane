<script lang="ts">
	import { onMount } from 'svelte';
	import { createTerminal, DARK_TERMINAL_THEME, LIGHT_TERMINAL_THEME, type TerminalAdapter, type TerminalEngine } from './index';
	import { theme } from '#lib/stores/theme.svelte.ts';

	interface Props {
		engine: TerminalEngine;
		convertEol?: boolean;
		/** Called once the terminal is open. */
		onready?: (term: TerminalAdapter) => void;
		ondata?: (data: string) => void;
	}

	let { engine, convertEol = true, onready, ondata }: Props = $props();
	let host: HTMLDivElement;
	let term = $state<TerminalAdapter | null>(null);
	let error = $state<string | null>(null);

	onMount(() => {
		let disposed = false;
		let instance: TerminalAdapter | null = null;
		const observer = new ResizeObserver(() => instance?.fit());
		createTerminal(engine, {
			convertEol,
			theme: theme.resolved === 'dark' ? DARK_TERMINAL_THEME : LIGHT_TERMINAL_THEME
		})
			.then((t) => {
				if (disposed) return t.dispose();
				instance = t;
				t.open(host);
				t.onData((d) => ondata?.(d));
				observer.observe(host);
				term = t;
				onready?.(t);
			})
			.catch((e: unknown) => {
				error = `Failed to start the ${engine} terminal: ${String(e)}`;
			});
		return () => {
			disposed = true;
			observer.disconnect();
			instance?.dispose();
		};
	});

	$effect(() => {
		term?.setTheme(theme.resolved === 'dark' ? DARK_TERMINAL_THEME : LIGHT_TERMINAL_THEME);
	});
</script>

{#if error}
	<p class="error" role="alert">{error}</p>
{/if}
<div class="terminal" bind:this={host} data-engine={engine}></div>

<style>
	.terminal {
		height: 100%;
		min-height: 240px;
		padding: 6px;
		border-radius: var(--radius);
		background: var(--term-bg);
		overflow: hidden;
	}
	.error {
		color: var(--danger);
	}
</style>
