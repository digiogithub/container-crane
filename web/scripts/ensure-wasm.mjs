// Builds the crane-wasm package when it is missing (dev, check, build:ui).
// `pnpm build` always rebuilds it through `pnpm run wasm`.
import { existsSync } from 'node:fs';
import { execSync } from 'node:child_process';

const pkg = new URL('../src/lib/wasm/pkg/crane_wasm.js', import.meta.url);
if (!existsSync(pkg)) {
	console.log('crane-wasm package missing; running `pnpm run wasm`');
	execSync('pnpm run wasm', { stdio: 'inherit' });
}
