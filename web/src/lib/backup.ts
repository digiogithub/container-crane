// Backup download and restore helpers.

export const BACKUP_WARNING =
	'A backup without a password contains the instance key in clear, and with it every stored credential (registry passwords, git tokens, kubeconfigs). Anyone who gets the file gets them all. Set a password unless you encrypt the file some other way.';

/** File name from a `Content-Disposition` header (`filename*=UTF-8''…` or `filename=…`), else `fallback`. */
export function filenameFromDisposition(header: string | null | undefined, fallback: string): string {
	if (!header) return fallback;
	const star = /filename\*\s*=\s*(?:UTF-8|utf-8)''([^;]+)/.exec(header);
	let name: string | undefined;
	if (star) {
		try {
			name = decodeURIComponent(star[1]!.trim());
		} catch {
			name = undefined;
		}
	}
	name ??= /filename\s*=\s*"([^"]*)"/.exec(header)?.[1] ?? /filename\s*=\s*([^;]+)/.exec(header)?.[1]?.trim();
	// Never let a header choose a path.
	const base = name?.split(/[\\/]/).pop()?.trim();
	return base || fallback;
}

/** Restart tracking: the server is back once it answered after being down, or answers as another instance. */
export interface RestartWatch {
	/** Instance id before the restore, if known. */
	before: string | null;
	sawDown: boolean;
}

export type Probe = { ok: true; instanceId: string } | { ok: false };

export function observeRestart(w: RestartWatch, probe: Probe): { watch: RestartWatch; back: boolean } {
	if (!probe.ok) return { watch: { ...w, sawDown: true }, back: false };
	const back = w.sawDown || (w.before !== null && probe.instanceId !== w.before);
	return { watch: w, back };
}
