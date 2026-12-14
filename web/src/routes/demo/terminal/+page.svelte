<script lang="ts">
	import TerminalView from '#lib/terminal/TerminalView.svelte';
	import type { TerminalAdapter } from '#lib/terminal/types.ts';
	import { settings } from '#lib/stores/settings.svelte.ts';

	let term = $state<TerminalAdapter | null>(null);
	let search = $state('');
	let line = '';

	const PROMPT = '\x1b[36mcrane\x1b[0m:\x1b[34m~\x1b[0m$ ';

	function banner(t: TerminalAdapter) {
		t.write(`\x1b[1mcontainer-crane terminal demo\x1b[0m (engine: ${t.engine}, ${t.cols}x${t.rows})\n`);
		t.write('Local echo only: no backend is contacted.\n\n');
		const colours = [31, 32, 33, 34, 35, 36];
		t.write(colours.map((c) => `\x1b[${c}m██\x1b[0m`).join(' ') + '\n');
		for (let i = 0; i < 16; i++) t.write(`\x1b[48;5;${i}m  `);
		t.write('\x1b[0m\n');
		t.write('Unicode: ✓ → ← λ 你好 🚢   Link: https://example.com/docs\n\n');
		t.write(PROMPT);
	}

	function onready(t: TerminalAdapter) {
		term = t;
		banner(t);
		t.focus();
	}

	function ondata(data: string) {
		if (!term) return;
		for (const ch of data) {
			if (ch === '\r') {
				const cmd = line.trim();
				line = '';
				term.write('\n');
				if (cmd === 'clear') term.clear();
				else if (cmd === 'help') term.write('commands: help, clear, date, colors\n');
				else if (cmd === 'date') term.write(new Date().toString() + '\n');
				else if (cmd === 'colors') for (let i = 16; i < 232; i += 36) term.write(Array.from({ length: 36 }, (_, j) => `\x1b[48;5;${i + j}m `).join('') + '\x1b[0m\n');
				else if (cmd) term.write(`${cmd}: command not found (demo)\n`);
				term.write(PROMPT);
			} else if (ch === '\x7f') {
				if (line.length > 0) {
					line = line.slice(0, -1);
					term.write('\b \b');
				}
			} else if (ch >= ' ') {
				line += ch;
				term.write(ch);
			}
		}
	}
</script>

<svelte:head><title>Terminal demo · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Terminal demo</h1>
	<span class="muted">Engine: <strong>{settings.terminalEngine}</strong> (change it in <a href="/settings">Settings</a>)</span>
</div>

{#if term?.supportsSearch}
	<form class="search" onsubmit={(e) => (e.preventDefault(), term?.findNext(search))}>
		<label class="sr-only" for="term-search">Search terminal</label>
		<input id="term-search" class="input" type="search" placeholder="Search output…" bind:value={search} />
		<button class="btn" type="button" onclick={() => term?.findPrevious(search)}>Previous</button>
		<button class="btn" type="submit">Next</button>
	</form>
{/if}

<div class="fill">
	{#key settings.terminalEngine}
		<TerminalView engine={settings.terminalEngine} {onready} {ondata} />
	{/key}
</div>

<style>
	.search {
		display: flex;
		gap: 8px;
		margin-bottom: 10px;
	}
	.fill {
		flex: 1;
		min-height: 300px;
	}
</style>
