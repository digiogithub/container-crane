import { EMPTY_PREFS, parsePrefs, prefsKey, toggle, type SidebarPrefs } from '#lib/sidebar.ts';

/** The signed-in user's sidebar layout, persisted in localStorage per user. */
class SidebarStore {
	#user: number | null = null;
	prefs = $state<SidebarPrefs>({ ...EMPTY_PREFS });
	/** Customize mode: every entry is shown with a visibility switch. */
	editing = $state(false);

	/** Loads the layout of `user` (no-op when already loaded). */
	use(user: number | null): void {
		if (user === this.#user && user != null) return;
		this.#user = user;
		let raw: string | null = null;
		try {
			raw = typeof localStorage === 'undefined' ? null : localStorage.getItem(prefsKey(user));
		} catch {
			raw = null;
		}
		this.prefs = parsePrefs(raw);
	}

	isCollapsed(id: string): boolean {
		return this.prefs.collapsed.includes(id);
	}

	isHidden(id: string): boolean {
		return this.prefs.hidden.includes(id);
	}

	toggleCollapsed(id: string): void {
		this.prefs = { ...this.prefs, collapsed: toggle(this.prefs.collapsed, id) };
		this.#save();
	}

	toggleHidden(id: string): void {
		this.prefs = { ...this.prefs, hidden: toggle(this.prefs.hidden, id) };
		this.#save();
	}

	reset(): void {
		this.prefs = { ...EMPTY_PREFS };
		this.#save();
	}

	#save(): void {
		try {
			localStorage.setItem(prefsKey(this.#user), JSON.stringify(this.prefs));
		} catch {
			// ignore: the layout still applies for this session
		}
	}
}

export const sidebar = new SidebarStore();
