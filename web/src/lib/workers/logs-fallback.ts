// Plain TypeScript twins of the crane-wasm LogBuffer and StreamDecoder (ADR 0004), used
// by the log worker when the WASM module cannot be loaded (a Content-Security-Policy
// without 'wasm-unsafe-eval', an old browser, a failed download). Same methods and
// results as the WASM classes (crates/crane-wasm/src/{logs,stream,ansi}.rs); parity is
// checked in logs-fallback.test.ts. Differences: regular expressions use the
// JavaScript engine (flag `u`), so a few Rust-only constructs are refused, and the
// level scan reads the first 200 UTF-16 units instead of 200 bytes.

const ESC = '\u001b';
const BEL = '\u0007';

/** Removes ANSI/VT escape sequences (CSI, OSC and friends, two-byte escapes). */
export function stripAnsi(s: string): string {
	if (!s.includes(ESC)) return s;
	let out = '';
	for (let i = 0; i < s.length; i++) {
		const c = s[i];
		if (c !== ESC) {
			out += c;
			continue;
		}
		const next = s[++i];
		if (next === '[') {
			while (++i < s.length) {
				const code = s.charCodeAt(i);
				if (code >= 0x40 && code <= 0x7e) break;
			}
		} else if (next === ']' || next === 'P' || next === 'X' || next === '^' || next === '_') {
			while (++i < s.length) {
				if (s[i] === BEL) break;
				if (s[i] === ESC && s[i + 1] === '\\') {
					i++;
					break;
				}
			}
		} else if (next === '(' || next === ')' || next === '*' || next === '+') {
			i++;
		}
	}
	return out;
}

/** Level codes, as in the WASM build: 0 unknown, 1 debug, 2 info, 3 warn, 4 error. */
export const enum Level {
	Unknown = 0,
	Debug = 1,
	Info = 2,
	Warn = 3,
	Error = 4
}

const WORDS: Record<string, Level> = {
	error: Level.Error,
	err: Level.Error,
	fatal: Level.Error,
	panic: Level.Error,
	crit: Level.Error,
	critical: Level.Error,
	alert: Level.Error,
	emerg: Level.Error,
	warn: Level.Warn,
	warning: Level.Warn,
	info: Level.Info,
	notice: Level.Info,
	debug: Level.Debug,
	trace: Level.Debug,
	dbg: Level.Debug
};

const KLOG: Record<string, Level> = { E: Level.Error, F: Level.Error, W: Level.Warn, I: Level.Info, D: Level.Debug };

/** Level named by a filter (`error`, `warn`...), or null for none/unknown. */
export function parseLevel(name: string): Level | null {
	switch (name.trim().toLowerCase()) {
		case 'error':
		case 'err':
			return Level.Error;
		case 'warn':
		case 'warning':
			return Level.Warn;
		case 'info':
			return Level.Info;
		case 'debug':
		case 'trace':
			return Level.Debug;
		default:
			return null;
	}
}

/** The first level word (or klog prefix such as `E0102`) near the start of a line. */
export function detectLevel(plain: string): Level {
	const words = plain.slice(0, 200).split(/[^A-Za-z0-9]+/).filter(Boolean);
	for (const [i, w] of words.entries()) {
		if (i === 0 && w.length === 5 && /^[EFWID]\d{4}$/.test(w)) return KLOG[w.charAt(0)] ?? Level.Unknown;
		if (w.length >= 3 && w.length <= 8) {
			const level = WORDS[w.toLowerCase()];
			if (level !== undefined) return level;
		}
	}
	return Level.Unknown;
}

interface Line {
	raw: string;
	plain: string;
	level: Level;
}

function line(raw: string): Line {
	const plain = stripAnsi(raw);
	return { raw, plain, level: detectLevel(plain) };
}

function escapeRegex(s: string): string {
	return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/** Line buffer with eviction of the oldest lines, filtering and level detection. */
export class JsLogBuffer {
	#lines: Line[] = [];
	#head = 0;
	#partial = '';
	#dropped = 0;
	readonly #max: number;

	constructor(maxLines: number) {
		this.#max = Math.max(1, maxLines);
	}

	/** Appends a chunk; complete lines are stored, the rest waits for more input. */
	push(chunk: string): number {
		let added = 0;
		let rest = chunk;
		let pos: number;
		while ((pos = rest.indexOf('\n')) >= 0) {
			let l = this.#partial + rest.slice(0, pos);
			this.#partial = '';
			rest = rest.slice(pos + 1);
			if (l.endsWith('\r')) l = l.slice(0, -1);
			this.#pushLine(l);
			added++;
		}
		this.#partial += rest;
		return added;
	}

	flush(): boolean {
		if (!this.#partial) return false;
		const l = this.#partial;
		this.#partial = '';
		this.#pushLine(l);
		return true;
	}

	#pushLine(raw: string) {
		if (this.len() === this.#max) {
			this.#head++;
			this.#dropped++;
			// Compact now and then instead of shifting on every eviction.
			if (this.#head > 4096 && this.#head * 2 > this.#lines.length) {
				this.#lines = this.#lines.slice(this.#head);
				this.#head = 0;
			}
		}
		this.#lines.push(line(raw));
	}

	#at(i: number): Line | undefined {
		return i < this.len() ? this.#lines[this.#head + i] : undefined;
	}

	len(): number {
		return this.#lines.length - this.#head;
	}

	dropped(): number {
		return this.#dropped;
	}

	clear(): void {
		this.#lines = [];
		this.#head = 0;
		this.#partial = '';
		this.#dropped = 0;
	}

	/** Indices of the lines matching `query` (text or regex) at `level` or above. Throws on a bad regex. */
	search(query: string, isRegex: boolean, caseSensitive: boolean, level: string): Uint32Array {
		return this.searchFrom(query, isRegex, caseSensitive, level, 0);
	}

	/** {@link search} over the lines from `start` on (indices stay absolute). */
	searchFrom(query: string, isRegex: boolean, caseSensitive: boolean, level: string, start: number): Uint32Array {
		let re: RegExp | null = null;
		if (query) {
			try {
				re = new RegExp(isRegex ? query : escapeRegex(query), caseSensitive ? 'u' : 'iu');
			} catch (e) {
				throw new Error(`invalid filter: ${e instanceof Error ? e.message : String(e)}`);
			}
		}
		const min = parseLevel(level);
		const out: number[] = [];
		const n = this.len();
		for (let i = Math.max(0, start); i < n; i++) {
			const l = this.#lines[this.#head + i]!;
			if (min !== null && (l.level < min || l.level === Level.Unknown)) continue;
			if (re && !re.test(l.plain)) continue;
			out.push(i);
		}
		return Uint32Array.from(out);
	}

	linesAt(indices: Uint32Array, plain: boolean): string[] {
		return Array.from(indices, (i) => {
			const l = this.#at(i);
			return l ? (plain ? l.plain : l.raw) : '';
		});
	}

	levelsAt(indices: Uint32Array): Uint8Array {
		return Uint8Array.from(indices, (i) => this.#at(i)?.level ?? Level.Unknown);
	}

	free(): void {
		this.clear();
	}
}

/** Docker log stream decoder: multiplexed frames (8-byte headers) or raw bytes, UTF-8 across chunks. */
export class JsStreamDecoder {
	#framing: 'auto' | 'raw' | 'docker';
	#pending = new Uint8Array(0);
	#utf8 = new TextDecoder('utf-8', { fatal: false });

	constructor(framing: string) {
		this.#framing = framing === 'raw' ? 'raw' : framing === 'docker' || framing === 'multiplexed' ? 'docker' : 'auto';
	}

	push(input: Uint8Array): string {
		return this.#utf8.decode(this.#deframe(input), { stream: true });
	}

	/** Ends the stream: raw leftovers are decoded, an incomplete frame is dropped. */
	finish(): string {
		const rest = this.#framing === 'docker' ? new Uint8Array(0) : this.#pending;
		this.#pending = new Uint8Array(0);
		return this.#utf8.decode(rest);
	}

	#deframe(input: Uint8Array): Uint8Array {
		if (this.#framing === 'raw' && this.#pending.length === 0) return input;
		const all = new Uint8Array(this.#pending.length + input.length);
		all.set(this.#pending);
		all.set(input, this.#pending.length);
		this.#pending = all;
		if (this.#framing === 'auto') {
			const f = detect(all);
			if (!f) return new Uint8Array(0);
			this.#framing = f;
		}
		if (this.#framing === 'raw') {
			this.#pending = new Uint8Array(0);
			return all;
		}
		const parts: Uint8Array[] = [];
		const view = new DataView(all.buffer, all.byteOffset, all.byteLength);
		let pos = 0;
		while (all.length - pos >= 8) {
			const size = view.getUint32(pos + 4);
			const end = pos + 8 + size;
			if (end > all.length) break;
			parts.push(all.subarray(pos + 8, end));
			pos = end;
		}
		this.#pending = all.slice(pos);
		const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
		let o = 0;
		for (const p of parts) {
			out.set(p, o);
			o += p.length;
		}
		return out;
	}

	free(): void {
		this.#pending = new Uint8Array(0);
	}
}

function detect(head: Uint8Array): 'raw' | 'docker' | null {
	const first = head[0];
	if (first === undefined) return null;
	if (first > 2) return 'raw';
	for (let i = 1; i < Math.min(4, head.length); i++) {
		if (head[i] !== 0) return 'raw';
		if (i === 3) return 'docker';
	}
	return null;
}
