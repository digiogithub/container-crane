import type { Status, SystemInfo } from './types';

export type ApiErrorKind = 'offline' | 'timeout' | 'http' | 'parse';

export class ApiError extends Error {
	constructor(
		readonly kind: ApiErrorKind,
		message: string,
		readonly status?: number
	) {
		super(message);
		this.name = 'ApiError';
	}
}

export type ApiResult<T> = { ok: true; data: T } | { ok: false; error: ApiError };

export interface RequestOptions {
	signal?: AbortSignal;
	/** Milliseconds before the request is aborted (default 8000). */
	timeout?: number;
	fetch?: typeof fetch;
}

const DEFAULT_TIMEOUT_MS = 8000;

/**
 * GETs a JSON endpoint. Never throws: network failures, timeouts and non-2xx
 * responses come back as `{ ok: false }` so views can render an offline state.
 */
export async function getJson<T>(path: string, options: RequestOptions = {}): Promise<ApiResult<T>> {
	const doFetch = options.fetch ?? globalThis.fetch.bind(globalThis);
	const controller = new AbortController();
	const timer = setTimeout(() => controller.abort(new DOMException('timeout', 'TimeoutError')), options.timeout ?? DEFAULT_TIMEOUT_MS);
	const onAbort = () => controller.abort(options.signal?.reason);
	options.signal?.addEventListener('abort', onAbort, { once: true });
	try {
		let response: Response;
		try {
			response = await doFetch(path, { headers: { Accept: 'application/json' }, credentials: 'same-origin', signal: controller.signal });
		} catch (e) {
			const timedOut = controller.signal.reason instanceof DOMException && controller.signal.reason.name === 'TimeoutError';
			return { ok: false, error: new ApiError(timedOut ? 'timeout' : 'offline', timedOut ? 'Request timed out' : `Server unreachable (${String(e)})`) };
		}
		if (!response.ok) {
			return { ok: false, error: new ApiError('http', `HTTP ${response.status} ${response.statusText}`.trim(), response.status) };
		}
		try {
			return { ok: true, data: (await response.json()) as T };
		} catch {
			return { ok: false, error: new ApiError('parse', 'Invalid JSON response', response.status) };
		}
	} finally {
		clearTimeout(timer);
		options.signal?.removeEventListener('abort', onAbort);
	}
}

export const api = {
	status: (options?: RequestOptions) => getJson<Status>('/api/status', options),
	systemInfo: (options?: RequestOptions) => getJson<SystemInfo>('/api/crane/system/info', options)
};
