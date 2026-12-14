// Prints raw and gzip sizes of the built client assets (run after `pnpm build`).
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { gzipSync } from 'node:zlib';

const root = new URL('../build', import.meta.url).pathname;
const files = [];
(function walk(dir) {
	for (const name of readdirSync(dir)) {
		const path = join(dir, name);
		if (statSync(path).isDirectory()) walk(path);
		else if (/\.(js|css|wasm|html)$/.test(name)) files.push(path);
	}
})(root);

const totals = {};
const rows = files.map((path) => {
	const buf = readFileSync(path);
	const gz = gzipSync(buf, { level: 9 }).length;
	const ext = path.split('.').pop();
	totals[ext] = totals[ext] ?? { raw: 0, gz: 0 };
	totals[ext].raw += buf.length;
	totals[ext].gz += gz;
	return { file: relative(root, path), raw: buf.length, gz };
});
rows.sort((a, b) => b.gz - a.gz);
const kb = (n) => (n / 1024).toFixed(1).padStart(8) + ' KB';
for (const r of rows.slice(0, 25)) console.log(`${kb(r.raw)} ${kb(r.gz)} gz  ${r.file}`);
console.log('--- totals by type');
for (const [ext, t] of Object.entries(totals)) console.log(`${ext.padEnd(5)} ${kb(t.raw)} ${kb(t.gz)} gz`);
