import { ThemeController, type ResolvedTheme, type ThemePreference } from './theme';

/** Reactive theme state for components (browser only; the app runs with `ssr = false`). */
class ThemeState {
	preference = $state<ThemePreference>('system');
	resolved = $state<ResolvedTheme>('light');
	#controller: ThemeController | null = null;

	init(): void {
		if (this.#controller || typeof window === 'undefined') return;
		const controller = new ThemeController({
			storage: window.localStorage,
			media: window.matchMedia('(prefers-color-scheme: dark)'),
			apply: (theme) => {
				document.documentElement.dataset.theme = theme;
				document.documentElement.style.colorScheme = theme;
			}
		});
		controller.subscribe((pref, resolved) => {
			this.preference = pref;
			this.resolved = resolved;
		});
		this.preference = controller.preference;
		this.resolved = controller.resolved;
		this.#controller = controller;
	}

	set(pref: ThemePreference): void {
		this.init();
		this.#controller?.set(pref);
	}
}

export const theme = new ThemeState();
