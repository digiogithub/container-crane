// The TypeScript log engine must give the same results as the crane-wasm build it
// stands in for: both run on the same inputs here.
import { beforeAll, describe, expect, it } from 'vitest';
import { initSync, LogBuffer, StreamDecoder } from '#lib/wasm/pkg/crane_wasm.js';
import { JsLogBuffer, JsStreamDecoder, detectLevel, stripAnsi } from './logs-fallback.ts';
import { incremental, type LastSearch } from './logs-search.ts';

type Fs = { readFileSync(path: URL): Uint8Array };

beforeAll(() => {
	const fs = (globalThis as unknown as { process: { getBuiltinModule(name: string): Fs } }).process.getBuiltinModule('fs');
	initSync({ module: fs.readFileSync(new URL('../wasm/pkg/crane_wasm_bg.wasm', import.meta.url)) });
});

const CORPUS = [
	'2026-12-14T10:00:00Z INFO server started on :9000',
	'\u001b[31mERROR\u001b[0m failed to connect: timeout',
	'level=warn msg="disk almost full" free=3%',
	'E1214 10:00:01.123456       1 controller.go:42] sync failed',
	'I1214 10:00:02.000000       1 leader.go:7] became leader',
	'[debug] cache hit key=user:42',
	'plain line without level',
	'Fatal: out of memory',
	'\u001b]0;title\u0007notice: reloaded config',
	'information about informational things',
	'trace: entering handler',
	'ünïcödé warning 🚀 text',
	''
];

function feed(chunks: string[], max = 1000): [LogBuffer, JsLogBuffer] {
	const w = new LogBuffer(max);
	const j = new JsLogBuffer(max);
	for (const c of chunks) {
		w.push(c);
		j.push(c);
	}
	return [w, j];
}

const all = (n: number) => Uint32Array.from({ length: n }, (_, i) => i);

describe('JsLogBuffer matches the WASM LogBuffer', () => {
	it('splits chunks into the same lines, levels and plain text', () => {
		const text = CORPUS.join('\r\n') + '\npartial';
		const chunks = [text.slice(0, 17), text.slice(17, 90), text.slice(90, 91), text.slice(91)];
		const [w, j] = feed(chunks);
		expect(j.len()).toBe(w.len());
		expect(j.flush()).toBe(w.flush());
		const idx = all(w.len());
		expect(j.linesAt(idx, false)).toEqual(w.linesAt(idx, false));
		expect(j.linesAt(idx, true)).toEqual(w.linesAt(idx, true));
		expect(Array.from(j.levelsAt(idx))).toEqual(Array.from(w.levelsAt(idx)));
	});

	it('finds the same lines for text, regex, case and level filters', () => {
		const [w, j] = feed([CORPUS.join('\n') + '\n']);
		const queries: [string, boolean, boolean, string][] = [
			['', false, false, ''],
			['error', false, false, ''],
			['ERROR', false, true, ''],
			['fail(ed)? to', true, false, ''],
			['a.b', false, false, ''],
			['', false, false, 'warn'],
			['', false, false, 'info'],
			['', false, false, 'debug'],
			['e', false, false, 'error'],
			['^\\[debug\\]', true, false, '']
		];
		for (const q of queries) {
			expect(Array.from(j.search(...q)), JSON.stringify(q)).toEqual(Array.from(w.search(...q)));
		}
		expect(() => j.search('(', true, false, '')).toThrow(/invalid filter/);
		expect(() => w.search('(', true, false, '')).toThrow();
	});

	it('evicts the oldest lines the same way', () => {
		const lines = Array.from({ length: 50 }, (_, i) => `line ${i} ${i % 3 ? 'info' : 'error'}`);
		const [w, j] = feed([lines.join('\n') + '\n'], 7);
		expect([j.len(), j.dropped()]).toEqual([w.len(), Number(w.dropped())]);
		const idx = all(w.len());
		expect(j.linesAt(idx, false)).toEqual(w.linesAt(idx, false));
		expect(Array.from(j.search('', false, false, 'error'))).toEqual(Array.from(w.search('', false, false, 'error')));
		j.clear();
		expect([j.len(), j.dropped()]).toEqual([0, 0]);
	});

	it('detects levels on the plain text', () => {
		expect(detectLevel('W0101 12:00 something')).toBe(3);
		expect(detectLevel('xW0101 nothing')).toBe(0);
		expect(stripAnsi('\u001b[1;32mok\u001b[0m \u001b(Bdone')).toBe('ok done');
	});
});

function frame(stream: number, bytes: Uint8Array): Uint8Array {
	const out = new Uint8Array(8 + bytes.length);
	out[0] = stream;
	new DataView(out.buffer).setUint32(4, bytes.length);
	out.set(bytes, 8);
	return out;
}

function concat(parts: Uint8Array[]): Uint8Array {
	const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
	let o = 0;
	for (const p of parts) {
		out.set(p, o);
		o += p.length;
	}
	return out;
}

function decodeBoth(framing: string, input: Uint8Array, cuts: number[]): [string, string] {
	const w = new StreamDecoder(framing);
	const j = new JsStreamDecoder(framing);
	let a = '';
	let b = '';
	let prev = 0;
	for (const c of [...cuts, input.length]) {
		a += w.push(input.subarray(prev, c));
		b += j.push(input.subarray(prev, c));
		prev = c;
	}
	return [a + w.finish(), b + j.finish()];
}

describe('JsStreamDecoder matches the WASM StreamDecoder', () => {
	const enc = new TextEncoder();
	const text = enc.encode('héllo wörld 🚀\nsecond line\n');

	it('deframes multiplexed streams split anywhere, also inside UTF-8 sequences', () => {
		const input = concat([frame(1, text.subarray(0, 3)), frame(2, text.subarray(3, 20)), frame(1, text.subarray(20))]);
		for (const framing of ['auto', 'docker']) {
			for (const cuts of [[], [1], [5, 9], [8, 11, 12, 30]]) {
				const [a, b] = decodeBoth(framing, input, cuts);
				expect(b).toBe(a);
				expect(b).toBe('héllo wörld 🚀\nsecond line\n');
			}
		}
	});

	it('passes raw streams through and replaces invalid bytes alike', () => {
		const bad = concat([text, Uint8Array.of(0xff, 0xc3), enc.encode('\nend')]);
		for (const framing of ['auto', 'raw']) {
			const [a, b] = decodeBoth(framing, bad, [2, 15]);
			expect(b).toBe(a);
		}
		const truncated = concat([text, Uint8Array.of(0xe2, 0x82)]);
		const [a, b] = decodeBoth('raw', truncated, [3]);
		expect(b).toBe(a);
	});

	it('drops an incomplete trailing frame like the WASM build', () => {
		const input = concat([frame(1, enc.encode('ok\n')), frame(1, enc.encode('cut')).subarray(0, 9)]);
		const [a, b] = decodeBoth('docker', input, []);
		expect(b).toBe(a);
	});
});

describe('incremental search', () => {
	it('equals a full search after appends and evictions, on both engines', () => {
		let seed = 7;
		const rnd = (n: number) => {
			seed = (seed * 1103515245 + 12345) % 2147483648;
			return seed % n;
		};
		for (const make of [(m: number) => new LogBuffer(m), (m: number) => new JsLogBuffer(m)]) {
			const b = make(40);
			let last: LastSearch | null = null;
			for (let round = 0; round < 60; round++) {
				const n = rnd(12);
				const chunk = Array.from({ length: n }, (_, i) => `${round}.${i} ${['error', 'info', 'warn x', 'plain'][rnd(4)]}`).join('\n');
				b.push(n ? chunk + '\n' : '');
				const len = b.len();
				const dropped = Number(b.dropped());
				const from = (start: number) => b.searchFrom('x', false, false, 'warn', start);
				const got: Uint32Array = (last && incremental(last, len, dropped, from)) || from(0);
				expect(Array.from(got), `round ${round}`).toEqual(Array.from(b.search('x', false, false, 'warn')));
				last = { key: '', indices: got.slice(), len, dropped };
			}
		}
	});

	it('gives up when the buffer was cleared behind its back', () => {
		const prev: LastSearch = { key: '', indices: Uint32Array.of(1, 2), len: 10, dropped: 5 };
		expect(incremental(prev, 3, 0, () => new Uint32Array(0))).toBeNull();
		expect(incremental(prev, 4, 5, () => new Uint32Array(0))).toBeNull();
	});
});
