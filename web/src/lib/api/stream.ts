// Streaming responses (logs, events, image pull progress).
import { send, type ApiError, type ApiResult, type RequestOptions } from './client';

/** Reads a response body chunk by chunk until it ends or `signal` aborts. Never throws. */
export async function readBody(response: Response, onChunk: (chunk: Uint8Array) => void, signal?: AbortSignal): Promise<'end' | 'aborted' | 'error'> {
	const reader = response.body?.getReader();
	if (!reader) return 'end';
	const cancel = () => void reader.cancel().catch(() => {});
	signal?.addEventListener('abort', cancel, { once: true });
	try {
		for (;;) {
			const { done, value } = await reader.read();
			if (done) return 'end';
			if (value?.length) onChunk(value);
		}
	} catch {
		return signal?.aborted ? 'aborted' : 'error';
	} finally {
		signal?.removeEventListener('abort', cancel);
	}
}

/** Splits a byte stream into text lines (UTF-8 safe across chunks). */
export class LineSplitter {
	#decoder = new TextDecoder();
	#partial = '';

	push(chunk: Uint8Array): string[] {
		const text = this.#partial + this.#decoder.decode(chunk, { stream: true });
		const lines = text.split('\n');
		this.#partial = lines.pop() ?? '';
		return lines.map((l) => (l.endsWith('\r') ? l.slice(0, -1) : l)).filter((l) => l.length > 0);
	}

	finish(): string[] {
		const rest = this.#partial + this.#decoder.decode();
		this.#partial = '';
		return rest.trim() ? [rest] : [];
	}
}

/** Parses newline-delimited JSON; invalid lines are skipped. */
export function parseJsonLines<T>(lines: string[]): T[] {
	const out: T[] = [];
	for (const line of lines) {
		try {
			out.push(JSON.parse(line) as T);
		} catch {
			// partial or non-JSON line: ignore
		}
	}
	return out;
}

/**
 * Opens a streaming GET and feeds JSON objects to `onItem` until the stream ends.
 * Returns the request error, if the stream could not be opened.
 */
export async function streamJson<T>(
	method: string,
	path: string,
	onItem: (item: T) => void,
	options: RequestOptions = {}
): Promise<ApiResult<'end' | 'aborted' | 'error'>> {
	const r = await send(method, path, { timeout: 15_000, ...options });
	if (!r.ok) return r;
	const splitter = new LineSplitter();
	const result = await readBody(r.data, (chunk) => parseJsonLines<T>(splitter.push(chunk)).forEach(onItem), options.signal);
	parseJsonLines<T>(splitter.finish()).forEach(onItem);
	return { ok: true, data: result };
}

export interface FollowHandle {
	stop(): void;
}

/**
 * Keeps a JSON-lines stream open (e.g. Docker events): reconnects with backoff when
 * it ends or fails, until `stop()`. `onState` reports whether the stream is live.
 */
export function followJson<T>(
	path: string,
	onItem: (item: T) => void,
	onState?: (state: 'live' | 'reconnecting' | 'failed', error?: ApiError) => void,
	options: RequestOptions = {}
): FollowHandle {
	const controller = new AbortController();
	let delay = 1000;
	const loop = async () => {
		while (!controller.signal.aborted) {
			let opened = false;
			const r = await streamJson<T>(
				'GET',
				path,
				(item) => {
					delay = 1000;
					onItem(item);
				},
				{
					...options,
					quiet: true,
					signal: controller.signal,
					fetch: (input, init) =>
						(options.fetch ?? globalThis.fetch.bind(globalThis))(input, init).then((res) => {
							opened = res.ok;
							if (opened) onState?.('live');
							return res;
						})
				}
			);
			if (controller.signal.aborted) return;
			if (!r.ok && (r.error.kind === 'forbidden' || r.error.kind === 'unauthorized' || r.error.kind === 'not_found')) {
				onState?.('failed', r.error);
				return;
			}
			onState?.('reconnecting', r.ok ? undefined : r.error);
			await new Promise((resolve) => setTimeout(resolve, delay));
			delay = Math.min(opened ? 1000 : delay * 2, 30_000);
		}
	};
	void loop();
	return { stop: () => controller.abort() };
}
