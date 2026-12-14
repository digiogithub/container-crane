<script lang="ts">
	import LogViewer, { type LogSource } from '#lib/components/LogViewer.svelte';

	let rate = $state(2000);

	const SAMPLES = [
		'\x1b[32mINFO\x1b[0m  http: GET /api/containers 200 {ms}ms',
		'\x1b[32mINFO\x1b[0m  scheduler: reconciled {n} services',
		'\x1b[33mWARN\x1b[0m  docker: slow response from /containers/json ({ms}ms)',
		'\x1b[31mERROR\x1b[0m kube: watch pods failed: connection reset by peer',
		'\x1b[90mDEBUG\x1b[0m cache: hit ratio 0.{n}',
		'level=info msg="stack deployed" stack=web-{n}',
		'{"level":"warn","msg":"certificate expires soon","days":{n}}',
		'E1214 10:00:{n}.000000 1 reflector.go:{ms}] failed to list *v1.Pod',
		'plain line without a level #{n}'
	];

	/** Generates synthetic log chunks at `rate` lines per second. */
	const source: LogSource = (push) => {
		let seq = 0;
		const tick = 100;
		const t = setInterval(() => {
			const n = Math.max(1, Math.round((rate * tick) / 1000));
			let chunk = '';
			for (let i = 0; i < n; i++) {
				seq++;
				const tpl = SAMPLES[seq % SAMPLES.length]!;
				const line = tpl.replace('{ms}', String((seq * 7) % 900)).replace('{n}', String(seq % 97));
				chunk += `${new Date().toISOString()} ${line}\n`;
			}
			// Split mid-line on purpose: the WASM buffer keeps partial lines.
			const cut = Math.floor(chunk.length / 2);
			push(chunk.slice(0, cut));
			push(chunk.slice(cut));
		}, tick);
		return () => clearInterval(t);
	};
</script>

<svelte:head><title>Log viewer demo · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Log viewer demo</h1>
	<label class="muted">
		Lines/s
		<select class="input" bind:value={rate}>
			<option value={100}>100</option>
			<option value={2000}>2,000</option>
			<option value={20000}>20,000</option>
		</select>
	</label>
</div>
<p class="muted intro">Synthetic logs are filtered in a Web Worker by the <code>crane-wasm</code> LogBuffer (Rust → WASM). Only the visible lines cross to the main thread.</p>

<div class="fill">
	<LogViewer {source} />
</div>

<style>
	.intro {
		margin: -8px 0 12px;
	}
	.fill {
		flex: 1;
		min-height: 0;
	}
</style>
