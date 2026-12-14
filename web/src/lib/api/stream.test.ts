import { describe, expect, it } from 'vitest';
import { LineSplitter, parseJsonLines, readBody, streamJson } from './stream';

const enc = new TextEncoder();

describe('LineSplitter', () => {
	it('splits across chunks, including split UTF-8', () => {
		const s = new LineSplitter();
		const euro = enc.encode('{"a":"€"}\n{"b"');
		expect(s.push(euro.slice(0, 7))).toEqual([]);
		expect(s.push(euro.slice(7))).toEqual(['{"a":"€"}']);
		expect(s.push(enc.encode(':1}\r\n\n'))).toEqual(['{"b":1}']);
		expect(s.push(enc.encode('tail'))).toEqual([]);
		expect(s.finish()).toEqual(['tail']);
	});

	it('skips invalid JSON lines', () => {
		expect(parseJsonLines<{ n: number }>(['{"n":1}', 'oops', '{"n":2}'])).toEqual([{ n: 1 }, { n: 2 }]);
	});
});

function streamOf(chunks: string[]): Response {
	const body = new ReadableStream<Uint8Array>({
		start(c) {
			for (const ch of chunks) c.enqueue(enc.encode(ch));
			c.close();
		}
	});
	return new Response(body, { status: 200 });
}

describe('streaming', () => {
	it('reads every chunk', async () => {
		const got: number[] = [];
		expect(await readBody(streamOf(['ab', 'cde']), (c) => got.push(c.length))).toBe('end');
		expect(got).toEqual([2, 3]);
	});

	it('streams JSON objects (image pull progress)', async () => {
		const items: { status: string }[] = [];
		const r = await streamJson<{ status: string }>('POST', '/x', (i) => items.push(i), {
			fetch: async () => streamOf(['{"status":"Pulling"}\n{"sta', 'tus":"Done"}\n'])
		});
		expect(r).toEqual({ ok: true, data: 'end' });
		expect(items.map((i) => i.status)).toEqual(['Pulling', 'Done']);
	});
});
