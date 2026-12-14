import { describe, expect, it } from 'vitest';
import { createTar, createTarBlob, normalizeTarPath, paxRecord, splitUstarPath, textEntry } from './tar';

const decoder = new TextDecoder();

interface Parsed {
	name: string;
	mode: number;
	size: number;
	mtime: number;
	typeflag: string;
	magic: string;
	version: string;
	data: Uint8Array;
	headerOffset: number;
}

function cstr(buf: Uint8Array, offset: number, length: number): string {
	const slice = buf.subarray(offset, offset + length);
	const end = slice.indexOf(0);
	return decoder.decode(end >= 0 ? slice.subarray(0, end) : slice);
}

const octal = (buf: Uint8Array, offset: number, length: number) => parseInt(cstr(buf, offset, length).trim() || '0', 8);

/** Independent reader: checks every header checksum, the padding and the end marker. */
function parseTar(buf: Uint8Array): Parsed[] {
	expect(buf.length % 512).toBe(0);
	const out: Parsed[] = [];
	let pax: Record<string, string> = {};
	let offset = 0;
	for (;;) {
		const h = buf.subarray(offset, offset + 512);
		if (h.every((b) => b === 0)) {
			// end of archive: two zero blocks, nothing after
			expect(buf.subarray(offset).every((b) => b === 0)).toBe(true);
			expect(buf.length - offset).toBe(1024);
			return out;
		}
		let sum = 0;
		for (let i = 0; i < 512; i++) sum += i >= 148 && i < 156 ? 0x20 : h[i]!;
		expect(octal(h, 148, 8)).toBe(sum);
		expect(h[154]).toBe(0);
		expect(h[155]).toBe(0x20);
		const size = octal(h, 124, 12);
		const typeflag = String.fromCharCode(h[156]!);
		const data = buf.subarray(offset + 512, offset + 512 + size);
		const padded = Math.ceil(size / 512) * 512;
		expect(buf.subarray(offset + 512 + size, offset + 512 + padded).every((b) => b === 0)).toBe(true);
		const prefix = cstr(h, 345, 155);
		const name = prefix ? `${prefix}/${cstr(h, 0, 100)}` : cstr(h, 0, 100);
		if (typeflag === 'x') {
			pax = {};
			for (const rec of decoder.decode(data).split('\n').filter(Boolean)) {
				const [len, kv] = [rec.slice(0, rec.indexOf(' ')), rec.slice(rec.indexOf(' ') + 1)];
				expect(Number(len)).toBe(new TextEncoder().encode(`${rec}\n`).length);
				pax[kv.slice(0, kv.indexOf('='))] = kv.slice(kv.indexOf('=') + 1);
			}
		} else {
			out.push({
				name: pax.path ?? name,
				mode: octal(h, 100, 8),
				size,
				mtime: octal(h, 136, 12),
				typeflag,
				magic: cstr(h, 257, 6),
				version: decoder.decode(h.subarray(263, 265)),
				data,
				headerOffset: offset
			});
			pax = {};
		}
		offset += 512 + padded;
	}
}

describe('tar writer', () => {
	it('writes ustar headers, data and padding that parse back', () => {
		const tar = createTar([
			textEntry('Dockerfile', 'FROM alpine:latest\nCOPY . /app\n'),
			{ name: './app/run.sh', size: 3, body: new Uint8Array([35, 33, 10]), mode: 0o755, mtime: 1_700_000_000 },
			{ name: 'app/empty.txt', size: 0, body: new Uint8Array() },
			{ name: 'app/data', size: 0, type: 'directory' },
			{ name: 'block.bin', size: 512, body: new Uint8Array(512).fill(7) }
		]);
		const entries = parseTar(tar);
		expect(entries.map((e) => [e.name, e.typeflag, e.size])).toEqual([
			['Dockerfile', '0', 31],
			['app/run.sh', '0', 3],
			['app/empty.txt', '0', 0],
			['app/data/', '5', 0],
			['block.bin', '0', 512]
		]);
		expect(decoder.decode(entries[0]!.data)).toBe('FROM alpine:latest\nCOPY . /app\n');
		expect(entries[0]!.mode).toBe(0o644);
		expect(entries[1]!.mode).toBe(0o755);
		expect(entries[1]!.mtime).toBe(1_700_000_000);
		expect(entries[3]!.mode).toBe(0o755);
		expect(entries.every((e) => e.magic === 'ustar' && e.version === '00')).toBe(true);
		expect(entries[4]!.data.every((b) => b === 7)).toBe(true);
		// exact layout: header + 1 data block for the Dockerfile
		expect(entries[1]!.headerOffset).toBe(1024);
	});

	it('uses the ustar prefix, then PAX, for long paths', () => {
		const mid = `${'d'.repeat(90)}/${'e'.repeat(60)}/file.txt`;
		expect(splitUstarPath(mid)).toEqual({ prefix: 'd'.repeat(90), name: `${'e'.repeat(60)}/file.txt` });
		const long = `${'x'.repeat(120)}/${'y'.repeat(120)}/${'z'.repeat(120)}.txt`;
		expect(splitUstarPath(long)).toBeNull();
		const unicode = `dir/${'ñ'.repeat(60)}.txt`; // 120+ bytes in UTF-8
		const entries = parseTar(createTar([textEntry(mid, 'a'), textEntry(long, 'b'), textEntry(unicode, 'c')]));
		expect(entries.map((e) => e.name)).toEqual([mid, long, unicode]);
		expect(entries.map((e) => decoder.decode(e.data))).toEqual(['a', 'b', 'c']);
	});

	it('computes self-inclusive PAX record lengths', () => {
		for (const v of ['a', 'x'.repeat(85), 'x'.repeat(86), 'x'.repeat(994), 'x'.repeat(995)]) {
			const rec = paxRecord('path', v);
			expect(Number(rec.slice(0, rec.indexOf(' ')))).toBe(rec.length);
		}
	});

	it('normalises paths and rejects escapes and duplicates', () => {
		expect(normalizeTarPath('./a//b/./c')).toBe('a/b/c');
		expect(normalizeTarPath('/abs\\win')).toBe('abs/win');
		expect(() => normalizeTarPath('a/../../etc')).toThrow(/leaves/);
		expect(() => normalizeTarPath('./')).toThrow(/Invalid/);
		expect(() => createTar([textEntry('a', '1'), textEntry('./a', '2')])).toThrow(/twice/);
		expect(() => createTar([{ name: 'a', size: 4 }])).toThrow(/no content/);
	});

	it('streams Blob bodies into an identical archive', async () => {
		const text = 'hello world\n'.repeat(100);
		const bytes = new TextEncoder().encode(text);
		const fromBytes = createTar([textEntry('Dockerfile', 'FROM scratch\n'), { name: 'big.txt', size: bytes.length, body: bytes }]);
		const blob = createTarBlob([textEntry('Dockerfile', 'FROM scratch\n'), { name: 'big.txt', size: bytes.length, body: new Blob([bytes]) }]);
		const fromBlob = new Uint8Array(await blob.arrayBuffer());
		expect(fromBlob).toEqual(fromBytes);
		expect(blob.type).toBe('application/x-tar');
	});

	it('writes an empty archive as two zero blocks', () => {
		const tar = createTar([]);
		expect(tar.length).toBe(1024);
		expect(parseTar(tar)).toEqual([]);
	});
});
