import { describe, expect, it } from 'vitest';
import { getJson } from './client';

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
