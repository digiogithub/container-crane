<script lang="ts">
	import LogViewer, { type LogSource } from './LogViewer.svelte';
	import type { ApiResult } from '#lib/api/client.ts';
	import { readBody } from '#lib/api/stream.ts';
	import type { Framing } from '#lib/workers/logs-client.ts';

	/**
	 * LogViewer fed by a streaming HTTP response (Docker or Kubernetes logs).
	 * `open` starts the request; bytes are decoded in the worker per `framing`.
	 */
	interface Props {
		open: (signal: AbortSignal) => Promise<ApiResult<Response>>;
		framing: Framing;
	}
	let { open, framing }: Props = $props();

	let status = $state('connecting…');
	let generation = $state(0);
	let ended = $state(false);

	const source: LogSource = (push, end) => {
		const ctrl = new AbortController();
		ended = false;
		status = 'connecting…';
		void (async () => {
			const r = await open(ctrl.signal);
			if (ctrl.signal.aborted) return;
			if (!r.ok) {
				status = `error: ${r.error.text}`;
				ended = true;
				return;
			}
			status = 'following';
			const result = await readBody(r.data, push, ctrl.signal);
			if (ctrl.signal.aborted) return;
			end();
			ended = true;
			status = result === 'end' ? 'stream ended' : 'connection lost';
		})();
		return () => ctrl.abort();
	};
</script>

<div class="stream">
	{#if ended}
		<button class="btn small reconnect" type="button" onclick={() => generation++}>Reload logs</button>
	{/if}
	{#key generation}
		<LogViewer {source} {framing} {status} />
	{/key}
</div>

<style>
	.stream {
		position: relative;
		height: 100%;
		min-height: 0;
		display: flex;
		flex-direction: column;
		gap: 6px;
	}
	.reconnect {
		align-self: flex-start;
	}
</style>
