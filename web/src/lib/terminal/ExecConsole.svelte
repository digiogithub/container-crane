<script lang="ts">
	import { onDestroy } from 'svelte';
	import TerminalView from './TerminalView.svelte';
	import type { Disposable, TerminalAdapter } from './types';
	import { docker, DEFAULT_SHELL, execSocketUrl } from '#lib/api/docker.ts';
	import { settings } from '#lib/stores/settings.svelte.ts';

	/** Interactive shell in a running container over the exec websocket bridge. */
	let { env, containerId }: { env: number; containerId: string } = $props();

	type Phase = 'idle' | 'connecting' | 'open' | 'closed' | 'error';
	let phase = $state<Phase>('idle');
	let message = $state('');
	let term: TerminalAdapter | null = null;
	let socket: WebSocket | null = null;
	let subs: Disposable[] = [];
	const encoder = new TextEncoder();

	function cleanup() {
		subs.forEach((d) => d.dispose());
		subs = [];
		if (socket && socket.readyState <= WebSocket.OPEN) socket.close();
		socket = null;
	}

	function sendResize(cols: number, rows: number) {
		if (socket?.readyState === WebSocket.OPEN && cols > 0 && rows > 0) socket.send(JSON.stringify({ type: 'resize', cols, rows }));
	}

	async function connect() {
		if (!term) return;
		cleanup();
		const t = term;
		phase = 'connecting';
		message = '';
		const created = await docker(env).createExec(containerId, DEFAULT_SHELL);
		if (!created.ok || !created.data?.Id) {
			phase = 'error';
			message = created.ok ? 'The server returned no exec id.' : created.error.text;
			return;
		}
		const ws = new WebSocket(execSocketUrl(env, created.data.Id));
		ws.binaryType = 'arraybuffer';
		socket = ws;
		ws.onopen = () => {
			phase = 'open';
			t.fit();
			sendResize(t.cols, t.rows);
			t.focus();
		};
		ws.onmessage = (ev) => {
			if (typeof ev.data === 'string') t.write(ev.data);
			else t.write(new Uint8Array(ev.data as ArrayBuffer));
		};
		ws.onerror = () => {
			if (phase === 'connecting') {
				phase = 'error';
				message = 'Could not open the console connection.';
			}
		};
		ws.onclose = (ev) => {
			if (socket !== ws) return;
			if (phase === 'open') t.write('\r\n\x1b[2m[session closed]\x1b[0m\r\n');
			if (phase !== 'error') phase = 'closed';
			if (ev.reason) message = ev.reason;
		};
		subs = [
			// Keystrokes go as binary frames so they are never mistaken for control messages.
			t.onData((d) => {
				if (ws.readyState === WebSocket.OPEN) ws.send(encoder.encode(d));
			}),
			t.onResize(({ cols, rows }) => sendResize(cols, rows))
		];
	}

	function onready(t: TerminalAdapter) {
		term = t;
		void connect();
	}

	onDestroy(cleanup);
</script>

<div class="console">
	<div class="bar">
		<span class="muted" role="status">
			{#if phase === 'connecting'}Connecting…{:else if phase === 'open'}Connected · {settings.terminalEngine}{:else if phase === 'closed'}Session closed{:else if phase === 'error'}<span
					class="form-error">{message}</span
				>{/if}
		</span>
		{#if phase === 'closed' || phase === 'error'}
			<button class="btn small" type="button" onclick={() => (term?.clear(), connect())}>Reconnect</button>
		{/if}
	</div>
	<div class="term">
		{#key settings.terminalEngine}
			<TerminalView engine={settings.terminalEngine} convertEol={false} {onready} />
		{/key}
	</div>
</div>

<style>
	.console {
		display: flex;
		flex-direction: column;
		gap: 8px;
		height: 100%;
		min-height: 0;
	}
	.bar {
		display: flex;
		align-items: center;
		gap: 10px;
		font-size: 12.5px;
	}
	.term {
		flex: 1;
		min-height: 300px;
	}
</style>
