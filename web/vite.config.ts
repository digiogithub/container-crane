import { defineConfig } from 'vitest/config';
import adapter from '@sveltejs/adapter-static';
import { withPwa } from '@vite-pwa/sveltekit';

/** Reads an environment variable without depending on Node's type definitions. */
const env = (name: string): string | undefined => (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env[name];

/** Theme colours shared by the manifest and `app.html` (keep in sync with `src/app.css`). */
const THEME_COLOR = '#0f766e';
const BACKGROUND_COLOR = '#0b1220';

export default defineConfig({
	plugins: [
		withPwa(
			{
				compilerOptions: {
					// Runes everywhere except third-party libraries.
					runes: ({ filename }) => (filename.split(/[/\\]/).includes('node_modules') ? undefined : true)
				},
				// SPA mode (ADR 0003): every unknown path is served index.html by the Rust server.
				adapter: adapter({ pages: 'build', assets: 'build', fallback: 'index.html', strict: true })
			},
			{
				registerType: 'prompt',
				// Absolute: SvelteKit emits relative asset paths, which would register the
				// worker relative to the current route (e.g. /demo/sw.js).
				base: '/',
				scope: '/',
				injectRegister: false,
				// The fallback page is precached as `/` (served by both `vite preview` and the Rust server).
				kit: { spa: { fallbackMapping: '/' }, adapterFallback: 'index.html' },
				manifest: {
					name: 'container-crane',
					short_name: 'crane',
					description: 'Manage Docker, Swarm and Kubernetes environments.',
					start_url: '/',
					scope: '/',
					display: 'standalone',
					theme_color: THEME_COLOR,
					background_color: BACKGROUND_COLOR,
					icons: [
						{ src: '/icons/icon-192.png', sizes: '192x192', type: 'image/png' },
						{ src: '/icons/icon-512.png', sizes: '512x512', type: 'image/png' },
						{ src: '/icons/maskable-512.png', sizes: '512x512', type: 'image/png', purpose: 'maskable' },
						{ src: '/icon.svg', sizes: 'any', type: 'image/svg+xml' }
					]
				},
				// Lazily loaded terminal engines (xterm ~370 KB, ghostty-web ~640 KB with its
				// embedded WASM) are not part of the shell: skip them in the precache and cache
				// them at runtime on first use (see runtimeCaching).
				maximumFileSizeToCacheInBytes: 256 * 1024,
				throwMaximumFileSizeToCacheInBytes: false,
				generateSW: {
					// App shell only: code, styles, icons. WASM and big lazy chunks are cached at runtime;
					// API responses are never cached (ADR 0003).
					globPatterns: ['client/**/*.{js,css,html,svg,png,ico,webmanifest,woff2}'],
					// SPA: there is no prerendered output for the plugin's default pattern to match.
					globStrict: false,
					// The precached SPA fallback (kit.spa) serves every navigation, also offline.
					navigateFallback: '/',
					navigateFallbackDenylist: [/^\/api(\/|$)/],
					cleanupOutdatedCaches: true,
					runtimeCaching: [
						{
							// Content-hashed build output (WASM, large lazy chunks): safe to cache forever.
							urlPattern: ({ url, sameOrigin }) => sameOrigin && url.pathname.startsWith('/_app/immutable/'),
							handler: 'CacheFirst',
							options: { cacheName: 'crane-immutable', expiration: { maxEntries: 64 } }
						}
					]
				}
			}
		)
	],
	server: {
		proxy: {
			// Override with CRANE_API_URL=http://127.0.0.1:9100 pnpm dev to use another server.
			'/api': { target: env('CRANE_API_URL') ?? 'http://127.0.0.1:9000', ws: true }
		}
	},
	worker: { format: 'es' },
	build: { target: 'es2022' },
	test: {
		expect: { requireAssertions: true },
		environment: 'node',
		include: ['src/**/*.{test,spec}.ts']
	}
});
