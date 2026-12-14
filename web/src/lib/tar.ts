// Minimal tar writer (POSIX ustar, PAX headers for long paths) used to send build
// contexts to the Docker Engine. Regular files and directories only.

const BLOCK = 512;
const encoder = new TextEncoder();

export interface TarEntry<T = Uint8Array> {
	/** Path inside the archive, `/`-separated (leading `./` or `/` is stripped). */
	name: string;
	/** Size in bytes of `body` (0 for directories). */
	size: number;
	/** File content; ignored for directories. */
	body?: T;
	/** Permission bits (default 0o644 for files, 0o755 for directories). */
	mode?: number;
	/** Modification time, Unix seconds (default 0 for reproducible contexts). */
	mtime?: number;
	type?: 'file' | 'directory';
}

/** Normalises an archive path; throws on empty paths and `..` segments. */
export function normalizeTarPath(path: string): string {
	const parts = path.replace(/\\/g, '/').split('/').filter((p) => p !== '' && p !== '.');
	if (!parts.length) throw new Error(`Invalid archive path “${path}”.`);
	if (parts.includes('..')) throw new Error(`Archive path “${path}” leaves the context.`);
	return parts.join('/');
}

function writeString(buf: Uint8Array, offset: number, length: number, value: string | Uint8Array): void {
	const bytes = typeof value === 'string' ? encoder.encode(value) : value;
	buf.set(bytes.subarray(0, length), offset);
}

/** Octal number, zero-padded to `length - 1` digits and NUL-terminated. */
function writeOctal(buf: Uint8Array, offset: number, length: number, value: number): void {
	const digits = Math.floor(value).toString(8);
	if (digits.length > length - 1) throw new Error(`Value ${value} does not fit a tar header field.`);
	writeString(buf, offset, length - 1, digits.padStart(length - 1, '0'));
	buf[offset + length - 1] = 0;
}

/** Splits a long UTF-8 path into ustar `prefix` (≤ 155 bytes) and `name` (≤ 100 bytes), or null. */
export function splitUstarPath(path: string): { prefix: string; name: string } | null {
	if (encoder.encode(path).length <= 100) return { prefix: '', name: path };
	for (let i = path.indexOf('/'); i >= 0; i = path.indexOf('/', i + 1)) {
		const prefix = path.slice(0, i);
		const name = path.slice(i + 1);
		if (encoder.encode(prefix).length <= 155 && name && encoder.encode(name).length <= 100) return { prefix, name };
	}
	return null;
}

/** One 512-byte ustar header with its checksum. */
export function tarHeader(fields: { name: string; prefix?: string; size: number; mode: number; mtime: number; typeflag: string }): Uint8Array {
	const h = new Uint8Array(BLOCK);
	writeString(h, 0, 100, fields.name);
	writeOctal(h, 100, 8, fields.mode);
	writeOctal(h, 108, 8, 0); // uid
	writeOctal(h, 116, 8, 0); // gid
	writeOctal(h, 124, 12, fields.size);
	writeOctal(h, 136, 12, fields.mtime);
	h.fill(0x20, 148, 156); // checksum computed with spaces
	writeString(h, 156, 1, fields.typeflag);
	writeString(h, 257, 6, 'ustar\0');
	writeString(h, 263, 2, '00');
	writeString(h, 265, 32, 'root');
	writeString(h, 297, 32, 'root');
	writeOctal(h, 329, 8, 0);
	writeOctal(h, 337, 8, 0);
	writeString(h, 345, 155, fields.prefix ?? '');
	let sum = 0;
	for (const b of h) sum += b;
	writeString(h, 148, 6, sum.toString(8).padStart(6, '0'));
	h[154] = 0;
	h[155] = 0x20;
	return h;
}

/** A PAX record `"<len> <key>=<value>\n"`, where len counts the whole record. */
export function paxRecord(key: string, value: string): string {
	const body = ` ${key}=${value}\n`;
	const bodyLen = encoder.encode(body).length;
	let len = bodyLen + 1;
	while (bodyLen + String(len).length !== len) len = bodyLen + String(len).length;
	return `${len}${body}`;
}

const padding = (size: number) => new Uint8Array((BLOCK - (size % BLOCK)) % BLOCK);

/**
 * Archive parts in order: headers and padding as bytes, file bodies passed through
 * unchanged (so a `File` can go straight into a `Blob` without being read).
 */
export function tarParts<T>(entries: TarEntry<T>[]): (Uint8Array | T)[] {
	const out: (Uint8Array | T)[] = [];
	const seen = new Set<string>();
	for (const entry of entries) {
		const isDir = entry.type === 'directory';
		const path = normalizeTarPath(entry.name) + (isDir ? '/' : '');
		if (seen.has(path)) throw new Error(`“${path}” appears twice in the archive.`);
		seen.add(path);
		const size = isDir ? 0 : entry.size;
		if (!Number.isSafeInteger(size) || size < 0) throw new Error(`Invalid size for “${path}”.`);
		const mode = entry.mode ?? (isDir ? 0o755 : 0o644);
		const mtime = Math.max(0, Math.floor(entry.mtime ?? 0));
		let split = splitUstarPath(path);
		if (!split) {
			const pax = encoder.encode(paxRecord('path', path));
			out.push(tarHeader({ name: 'PaxHeader', size: pax.length, mode: 0o644, mtime, typeflag: 'x' }), pax, padding(pax.length));
			split = { prefix: '', name: path.slice(0, 99) };
		}
		out.push(tarHeader({ ...split, size, mode, mtime, typeflag: isDir ? '5' : '0' }));
		if (!isDir && size > 0) {
			if (entry.body === undefined) throw new Error(`“${path}” has no content.`);
			out.push(entry.body, padding(size));
		}
	}
	out.push(new Uint8Array(BLOCK * 2)); // end-of-archive marker
	return out;
}

/** Builds a whole archive in memory. */
export function createTar(entries: TarEntry<Uint8Array>[]): Uint8Array {
	const parts = tarParts(entries);
	const total = parts.reduce((n, p) => n + p.length, 0);
	const out = new Uint8Array(total);
	let offset = 0;
	for (const p of parts) {
		out.set(p, offset);
		offset += p.length;
	}
	return out;
}

/** Builds an archive as a Blob; file bodies may be Blobs/Files (not read into memory). */
export function createTarBlob(entries: TarEntry<Blob | Uint8Array>[]): Blob {
	return new Blob(tarParts(entries) as BlobPart[], { type: 'application/x-tar' });
}

/** Text file entry helper. */
export function textEntry(name: string, text: string, mode?: number): TarEntry<Uint8Array> {
	const body = encoder.encode(text);
	return { name, size: body.length, body, mode };
}
