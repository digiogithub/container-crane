// Exercises the crane-wasm StreamDecoder binding the log worker uses (the Rust
// logic has its own native tests in crates/crane-wasm/src/stream.rs).
import { beforeAll, describe, expect, it } from 'vitest';
import { initSync, StreamDecoder } from '#lib/wasm/pkg/crane_wasm.js';

type Fs = { readFileSync(path: URL): Uint8Array };

beforeAll(() => {
	const fs = (globalThis as unknown as { process: { getBuiltinModule(name: string): Fs } }).process.getBuiltinModule('fs');
	initSync({ module: fs.readFileSync(new URL('../wasm/pkg/crane_wasm_bg.wasm', import.meta.url)) });
});

function frame(stream: number, text: string): Uint8Array {
	const payload = new TextEncoder().encode(text);
	const out = new Uint8Array(8 + payload.length);
	out[0] = stream;
	new DataView(out.buffer).setUint32(4, payload.length);
	out.set(payload, 8);
	return out;
}

function concat(...parts: Uint8Array[]): Uint8Array {
	const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
	let o = 0;
	for (const p of parts) {
		out.set(p, o);
		o += p.length;
	}
	return out;
}

describe('StreamDecoder (WASM)', () => {
	it('decodes Docker multiplexed frames split at arbitrary points', () => {
		const input = concat(frame(1, '2026-12-14T10:00:00Z INFO hello\n'), frame(2, 'ERROR ünï €\n'));
		const d = new StreamDecoder('docker');
		let text = '';
		for (let i = 0; i < input.length; i += 5) text += d.push(input.subarray(i, i + 5));
		text += d.finish();
		expect(text).toBe('2026-12-14T10:00:00Z INFO hello\nERROR ünï €\n');
		d.free();
	});

	it('detects raw (TTY) streams in auto mode', () => {
		const d = new StreamDecoder('auto');
		expect(d.push(new TextEncoder().encode('plain tty output\r\n'))).toBe('plain tty output\r\n');
		expect(d.framing()).toBe('raw');
		d.free();
	});
});
