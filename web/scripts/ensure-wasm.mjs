// Builds the crane-wasm package when it is missing or older than the crate's sources
// (dev, check, build:ui). `pnpm build` always rebuilds it through `pnpm run wasm`.
import { existsSync, readdirSync, statSync } from 'node:fs';
import { execSync } from 'node:child_process';

const pkg = new URL('../src/lib/wasm/pkg/crane_wasm.js', import.meta.url);
const crate = new URL('../../crates/crane-wasm/', import.meta.url);

/** Newest modification time (ms) of the crate's Cargo.toml and `src/` tree. */
function newestSource() {
	let newest = 0;
	const visit = (url) => {
		for (const entry of readdirSync(url, { withFileTypes: true })) {
			const child = new URL(entry.name + (entry.isDirectory() ? '/' : ''), url);
			if (entry.isDirectory()) visit(child);
			else newest = Math.max(newest, statSync(child).mtimeMs);
		}
	};
	if (!existsSync(crate)) return 0;
	newest = statSync(new URL('Cargo.toml', crate)).mtimeMs;
	visit(new URL('src/', crate));
	return newest;
}

if (!existsSync(pkg)) {
	console.log('crane-wasm package missing; running `pnpm run wasm`');
	execSync('pnpm run wasm', { stdio: 'inherit' });
} else if (newestSource() > statSync(pkg).mtimeMs) {
	console.log('crane-wasm sources changed since the last build; running `pnpm run wasm`');
	execSync('pnpm run wasm', { stdio: 'inherit' });
}
