import { afterEach, describe, expect, it } from 'vitest';
import { apiHooks, getJson, kindForStatus, request } from './client';

const json = (body: unknown, init?: ResponseInit) => new Response(JSON.stringify(body), { headers: { 'content-type': 'application/json' }, ...init });

describe('getJson', () => {
	it('returns data on success', async () => {
		const r = await getJson<{ Version: string }>('/api/status', { fetch: async () => json({ Version: '2.33.0' }) });
		expect(r).toEqual({ ok: true, data: { Version: '2.33.0' } });
	});

	it('maps network failures to offline', async () => {
		const r = await getJson('/api/status', {
			fetch: async () => {
				throw new TypeError('Failed to fetch');
			}
		});
		expect(r.ok).toBe(false);
		if (!r.ok) expect(r.error.kind).toBe('offline');
	});

	it('maps non-2xx to http errors', async () => {
		const r = await getJson('/api/x', { fetch: async () => json({}, { status: 502, statusText: 'Bad Gateway' }) });
		expect(r.ok || r.error.status).toBe(502);
	});

	it('times out', async () => {
		const never: typeof fetch = (_input, init) =>
			new Promise((_, reject) => init?.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError'))));
		const r = await getJson('/api/slow', { fetch: never, timeout: 10 });
		expect(r.ok || r.error.kind).toBe('timeout');
	});
});

describe('kindForStatus', () => {
	it('maps statuses to UI states', () => {
		expect([401, 403, 404, 409, 400, 422, 429, 500, 502, 418].map(kindForStatus)).toEqual([
			'unauthorized',
			'forbidden',
			'not_found',
			'conflict',
			'invalid',
			'invalid',
			'rate_limited',
			'server',
			'server',
			'http'
		]);
	});
});

describe('request', () => {
	afterEach(() => {
		apiHooks.onUnauthorized = undefined;
		apiHooks.onError = undefined;
	});

	it('reads {message, details} and notifies the error hook', async () => {
		const seen: string[] = [];
		apiHooks.onError = (e, method) => seen.push(`${method} ${e.kind} ${e.details}`);
		const r = await request('POST', '/api/x', { fetch: async () => json({ message: 'Access denied', details: 'Missing permission resource.operate' }, { status: 403 }) });
		expect(r.ok).toBe(false);
		if (!r.ok) {
			expect(r.error.kind).toBe('forbidden');
			expect(r.error.text).toBe('Access denied: Missing permission resource.operate');
		}
		expect(seen).toEqual(['POST forbidden Missing permission resource.operate']);
	});

	it('calls onUnauthorized for 401 but not for quiet requests', async () => {
		let expired = 0;
		apiHooks.onUnauthorized = () => expired++;
		const unauthorized = async () => json({ message: 'Unauthorized' }, { status: 401 });
		await request('GET', '/api/users/me', { fetch: unauthorized, quiet: true });
		expect(expired).toBe(0);
		await request('GET', '/api/endpoints', { fetch: unauthorized });
		expect(expired).toBe(1);
	});

	it('keeps plain-text error bodies as details', async () => {
		const r = await request('GET', '/api/x', { fetch: async () => new Response('upstream exploded', { status: 502 }) });
		expect(r.ok || r.error.details).toBe('upstream exploded');
	});

	it('returns null for empty bodies and sends JSON', async () => {
		let sent: RequestInit | undefined;
		const r = await request('POST', '/api/x', {
			json: { a: 1 },
			query: { all: 1, skip: undefined },
			fetch: async (input, init) => {
				sent = init;
				expect(String(input)).toBe('/api/x?all=1');
				return new Response(null, { status: 204 });
			}
		});
		expect(r).toEqual({ ok: true, data: null });
		expect(sent?.body).toBe('{"a":1}');
		expect((sent?.headers as Record<string, string>)['Content-Type']).toBe('application/json');
		expect(sent?.credentials).toBe('same-origin');
	});

	it('reports aborts without notifying', async () => {
		const seen: string[] = [];
		apiHooks.onError = (e) => seen.push(e.kind);
		const ctrl = new AbortController();
		ctrl.abort();
		const r = await request('GET', '/api/x', {
			signal: ctrl.signal,
			fetch: (_i, init) => Promise.reject(init?.signal?.reason ?? new Error('aborted'))
		});
		expect(r.ok || r.error.kind).toBe('aborted');
		expect(seen).toEqual([]);
	});
});
