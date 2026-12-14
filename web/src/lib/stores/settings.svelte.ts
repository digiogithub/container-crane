import type { TerminalEngine } from '#lib/terminal/types.ts';

const KEY = 'crane.settings';

interface Persisted {
	terminalEngine: TerminalEngine;
}

const DEFAULTS: Persisted = { terminalEngine: 'xterm' };

function load(): Persisted {
	try {
		const raw = typeof localStorage === 'undefined' ? null : localStorage.getItem(KEY);
		const parsed = raw ? (JSON.parse(raw) as Partial<Persisted>) : {};
		return { terminalEngine: parsed.terminalEngine === 'ghostty' ? 'ghostty' : DEFAULTS.terminalEngine };
	} catch {
		return { ...DEFAULTS };
	}
}

/** User settings persisted in localStorage. */
class Settings {
	#data = $state<Persisted>(load());

	get terminalEngine(): TerminalEngine {
		return this.#data.terminalEngine;
	}

	set terminalEngine(engine: TerminalEngine) {
		this.#data.terminalEngine = engine;
		this.#save();
	}

	#save(): void {
		try {
			localStorage.setItem(KEY, JSON.stringify(this.#data));
		} catch {
			// ignore: settings still apply for this session
		}
	}
}

export const settings = new Settings();
