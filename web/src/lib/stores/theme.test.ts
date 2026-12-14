import { describe, expect, it, vi } from 'vitest';
import { nextPreference, parsePreference, resolveTheme, THEME_STORAGE_KEY, ThemeController, type ThemeEnv } from './theme';

function memoryStorage(initial: Record<string, string> = {}) {
	const data = new Map(Object.entries(initial));
	return {
		getItem: (k: string) => data.get(k) ?? null,
		setItem: (k: string, v: string) => void data.set(k, v),
		data
	};
}

function fakeMedia(matches: boolean) {
	let listener: (() => void) | null = null;
	return {
		matches,
		addEventListener: (_: string, fn: () => void) => void (listener = fn),
		removeEventListener: vi.fn(),
		fire(next: boolean) {
			this.matches = next;
			listener?.();
		}
	};
}

describe('theme helpers', () => {
	it('parses and resolves preferences', () => {
		expect(parsePreference('dark')).toBe('dark');
		expect(parsePreference('neon')).toBe('system');
		expect(parsePreference(null)).toBe('system');
		expect(resolveTheme('system', true)).toBe('dark');
		expect(resolveTheme('light', true)).toBe('light');
		expect(nextPreference('dark')).toBe('system');
	});
});

describe('ThemeController', () => {
	it('loads the stored preference and applies it', () => {
		const apply = vi.fn();
		const c = new ThemeController({ storage: memoryStorage({ [THEME_STORAGE_KEY]: 'dark' }), media: fakeMedia(false), apply } as unknown as ThemeEnv);
		expect(c.preference).toBe('dark');
		expect(apply).toHaveBeenLastCalledWith('dark');
	});

	it('persists changes and follows the system in system mode', () => {
		const storage = memoryStorage();
		const media = fakeMedia(false);
		const apply = vi.fn();
		const c = new ThemeController({ storage, media, apply } as unknown as ThemeEnv);
		expect(c.resolved).toBe('light');
		media.fire(true);
		expect(apply).toHaveBeenLastCalledWith('dark');
		c.set('light');
		expect(storage.data.get(THEME_STORAGE_KEY)).toBe('light');
		media.fire(true);
		expect(apply).toHaveBeenLastCalledWith('light');
		c.destroy();
		expect(media.removeEventListener).toHaveBeenCalled();
	});

	it('survives a throwing storage', () => {
		const storage = {
			getItem: () => {
				throw new Error('denied');
			},
			setItem: () => {
				throw new Error('denied');
			}
		};
		const c = new ThemeController({ storage, media: null, apply: vi.fn() });
		expect(c.preference).toBe('system');
		expect(() => c.set('dark')).not.toThrow();
		expect(c.resolved).toBe('dark');
	});
});
