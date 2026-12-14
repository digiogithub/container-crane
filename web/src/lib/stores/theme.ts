export type ThemePreference = 'light' | 'dark' | 'system';
export type ResolvedTheme = 'light' | 'dark';

/** localStorage key; also read by the inline script in `app.html`. */
export const THEME_STORAGE_KEY = 'crane.theme';
export const THEME_PREFERENCES: readonly ThemePreference[] = ['system', 'light', 'dark'];

export function parsePreference(value: unknown): ThemePreference {
	return value === 'light' || value === 'dark' || value === 'system' ? value : 'system';
}

export function resolveTheme(pref: ThemePreference, systemDark: boolean): ResolvedTheme {
	return pref === 'system' ? (systemDark ? 'dark' : 'light') : pref;
}

export function nextPreference(pref: ThemePreference): ThemePreference {
	const i = THEME_PREFERENCES.indexOf(pref);
	return THEME_PREFERENCES[(i + 1) % THEME_PREFERENCES.length]!;
}

/** Dependencies injected so the controller is testable outside a browser. */
export interface ThemeEnv {
	storage: Pick<Storage, 'getItem' | 'setItem'> | null;
	/** `matchMedia('(prefers-color-scheme: dark)')` or null. */
	media: Pick<MediaQueryList, 'matches' | 'addEventListener' | 'removeEventListener'> | null;
	apply: (theme: ResolvedTheme) => void;
}

/**
 * Framework-agnostic theme controller: reads/persists the preference, follows the
 * system setting while in `system` mode and applies the resolved theme.
 */
export class ThemeController {
	#env: ThemeEnv;
	#pref: ThemePreference;
	#listeners = new Set<(pref: ThemePreference, resolved: ResolvedTheme) => void>();
	#onMedia = () => this.#apply();

	constructor(env: ThemeEnv) {
		this.#env = env;
		let stored: string | null = null;
		try {
			stored = env.storage?.getItem(THEME_STORAGE_KEY) ?? null;
		} catch {
			// storage can throw in private mode or sandboxed iframes
		}
		this.#pref = parsePreference(stored);
		env.media?.addEventListener('change', this.#onMedia);
		this.#apply();
	}

	get preference(): ThemePreference {
		return this.#pref;
	}

	get resolved(): ResolvedTheme {
		return resolveTheme(this.#pref, this.#env.media?.matches ?? false);
	}

	set(pref: ThemePreference): void {
		this.#pref = pref;
		try {
			this.#env.storage?.setItem(THEME_STORAGE_KEY, pref);
		} catch {
			// ignore persistence failures; the theme still applies for this session
		}
		this.#apply();
	}

	subscribe(fn: (pref: ThemePreference, resolved: ResolvedTheme) => void): () => void {
		this.#listeners.add(fn);
		return () => this.#listeners.delete(fn);
	}

	destroy(): void {
		this.#env.media?.removeEventListener('change', this.#onMedia);
		this.#listeners.clear();
	}

	#apply(): void {
		const resolved = this.resolved;
		this.#env.apply(resolved);
		for (const fn of this.#listeners) fn(this.#pref, resolved);
	}
}
