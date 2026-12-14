import type { Status, SystemInfo } from './types';

/**
 * What went wrong with a request. HTTP statuses are mapped to kinds so views can
 * render a state (sign in again, no permission, not found, …) without parsing codes.
 */
export type ApiErrorKind =
	| 'offline'
	| 'timeout'
	| 'aborted'
	| 'unauthorized'
	| 'forbidden'
	| 'not_found'
	| 'conflict'
	| 'invalid'
	| 'rate_limited'
	| 'server'
	| 'http'
	| 'parse';

export class ApiError extends Error {
	constructor(
		readonly kind: ApiErrorKind,
		message: string,
		readonly status?: number,
		/** Server-provided explanation (`details` of `{message, details}`), if any. */
		readonly details?: string
	) {
		super(message);
		this.name = 'ApiError';
	}

	/** Best human-readable text: the details when present, else the message. */
	get text(): string {
		return this.details ? `${this.message}: ${this.details}` : this.message;
	}
}

export type ApiResult<T> = { ok: true; data: T } | { ok: false; error: ApiError };

export interface RequestOptions {
	signal?: AbortSignal;
	/** Milliseconds before the request (headers for streams) is aborted (default 8000; 0 = none). */
	timeout?: number;
	fetch?: typeof fetch;
	/** JSON body (serialised, `Content-Type: application/json`). */
	json?: unknown;
	/** Raw body (string, bytes, …). */
	body?: BodyInit;
	headers?: Record<string, string>;
	/** Query parameters appended to the path (undefined values skipped). */
	query?: Record<string, string | number | boolean | undefined>;
	/** Do not notify the global handlers (session expiry, toasts). */
	quiet?: boolean;
}

/** Maps an HTTP status (non-2xx) to an error kind. */
export function kindForStatus(status: number): ApiErrorKind {
	if (status === 401) return 'unauthorized';
	if (status === 403) return 'forbidden';
	if (status === 404) return 'not_found';
	if (status === 409) return 'conflict';
	if (status === 400 || status === 422) return 'invalid';
	if (status === 429) return 'rate_limited';
	if (status >= 500) return 'server';
	return 'http';
}

/** Global reactions to failed requests, installed by the app shell (session store, toasts). */
export interface ApiHooks {
	/** A request got 401: the session is gone. */
	onUnauthorized?: () => void;
	/** Any other failed request (not called for `quiet` requests or aborts). */
	onError?: (error: ApiError, method: string) => void;
}

export const apiHooks: ApiHooks = {};

const DEFAULT_TIMEOUT_MS = 8000;

export function withQuery(path: string, query?: RequestOptions['query']): string {
	if (!query) return path;
	const params = new URLSearchParams();
	for (const [k, v] of Object.entries(query)) if (v !== undefined) params.set(k, String(v));
	const qs = params.toString();
	return qs ? `${path}${path.includes('?') ? '&' : '?'}${qs}` : path;
}

/** Reads `{message, details}` (ours, Docker's `{message}`, Kubernetes' Status) from an error response. */
export async function errorFromResponse(response: Response): Promise<ApiError> {
	const kind = kindForStatus(response.status);
	let message = `HTTP ${response.status} ${response.statusText}`.trim();
	let details: string | undefined;
	try {
		const text = await response.text();
		if (text) {
			try {
				const body = JSON.parse(text) as { message?: unknown; details?: unknown; reason?: unknown };
				if (typeof body.message === 'string' && body.message) message = body.message;
				if (typeof body.details === 'string' && body.details) details = body.details;
			} catch {
				details = text.slice(0, 500);
			}
		}
	} catch {
		// body unreadable: keep the status line
	}
	return new ApiError(kind, message, response.status, details);
}

function report(error: ApiError, method: string, quiet: boolean | undefined): void {
	if (quiet || error.kind === 'aborted') return;
	if (error.kind === 'unauthorized') apiHooks.onUnauthorized?.();
	else apiHooks.onError?.(error, method);
}

/**
 * Sends a request and returns the raw response once headers arrive (for streams and
 * non-JSON bodies). Never throws.
 */
export async function send(method: string, path: string, options: RequestOptions = {}): Promise<ApiResult<Response>> {
	const doFetch = options.fetch ?? globalThis.fetch.bind(globalThis);
	const controller = new AbortController();
	const timeout = options.timeout ?? DEFAULT_TIMEOUT_MS;
	const timer = timeout > 0 ? setTimeout(() => controller.abort(new DOMException('timeout', 'TimeoutError')), timeout) : undefined;
	const onAbort = () => controller.abort(options.signal?.reason);
	if (options.signal?.aborted) onAbort();
	options.signal?.addEventListener('abort', onAbort, { once: true });
	const headers: Record<string, string> = { Accept: 'application/json', ...options.headers };
	let body = options.body;
	if (options.json !== undefined) {
		body = JSON.stringify(options.json);
		headers['Content-Type'] ??= 'application/json';
	}
	try {
		let response: Response;
		try {
			response = await doFetch(withQuery(path, options.query), { method, headers, body, credentials: 'same-origin', signal: controller.signal });
		} catch (e) {
			const reason = controller.signal.reason;
			const timedOut = reason instanceof DOMException && reason.name === 'TimeoutError';
			const error = timedOut
				? new ApiError('timeout', 'Request timed out')
				: options.signal?.aborted
					? new ApiError('aborted', 'Request cancelled')
					: new ApiError('offline', `Server unreachable (${String(e)})`);
			report(error, method, options.quiet);
			return { ok: false, error };
		}
		if (!response.ok) {
			const error = await errorFromResponse(response);
			report(error, method, options.quiet);
			return { ok: false, error };
		}
		return { ok: true, data: response };
	} finally {
		if (timer) clearTimeout(timer);
		options.signal?.removeEventListener('abort', onAbort);
	}
}

/** Sends a request and parses a JSON response (empty bodies, e.g. 204, give `null`). Never throws. */
export async function request<T>(method: string, path: string, options: RequestOptions = {}): Promise<ApiResult<T>> {
	const r = await send(method, path, options);
	if (!r.ok) return r;
	const response = r.data;
	let text: string;
	try {
		text = await response.text();
	} catch (e) {
		const error = new ApiError(options.signal?.aborted ? 'aborted' : 'offline', `Response interrupted (${String(e)})`, response.status);
		report(error, method, options.quiet);
		return { ok: false, error };
	}
	if (!text) return { ok: true, data: null as T };
	try {
		return { ok: true, data: JSON.parse(text) as T };
	} catch {
		const error = new ApiError('parse', 'Invalid JSON response', response.status);
		report(error, method, options.quiet);
		return { ok: false, error };
	}
}

/** GETs a JSON endpoint. Never throws. */
export function getJson<T>(path: string, options: RequestOptions = {}): Promise<ApiResult<T>> {
	return request<T>('GET', path, options);
}

export const http = {
	get: <T>(path: string, options?: RequestOptions) => request<T>('GET', path, options),
	post: <T>(path: string, json?: unknown, options?: RequestOptions) => request<T>('POST', path, { ...options, json }),
	put: <T>(path: string, json?: unknown, options?: RequestOptions) => request<T>('PUT', path, { ...options, json }),
	patch: <T>(path: string, json?: unknown, options?: RequestOptions) => request<T>('PATCH', path, { ...options, json }),
	delete: <T = null>(path: string, options?: RequestOptions) => request<T>('DELETE', path, options)
};

export const api = {
	status: (options?: RequestOptions) => getJson<Status>('/api/status', options),
	systemInfo: (options?: RequestOptions) => getJson<SystemInfo>('/api/crane/system/info', options)
};
