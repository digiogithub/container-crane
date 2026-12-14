// Saves a response fetched through the API client (which sends the session's
// credentials) as a file: fetch -> blob -> object URL -> anchor click. No token ever
// goes into a URL.
import type { ApiResult } from '#lib/api/client.ts';
import { toasts } from '#lib/stores/toast.svelte.ts';

/** Offers `blob` as a download named `name`. */
export function saveBlob(blob: Blob, name: string): void {
	const href = URL.createObjectURL(blob);
	const a = document.createElement('a');
	a.href = href;
	a.download = name;
	document.body.append(a);
	a.click();
	a.remove();
	setTimeout(() => URL.revokeObjectURL(href), 1000);
}

/**
 * Awaits a raw response, saves its body under the name `nameFor` picks from the
 * `Content-Disposition` header, and toasts the outcome. Returns whether it saved.
 */
export async function downloadResponse(pending: Promise<ApiResult<Response>>, nameFor: (disposition: string | null) => string, what: string): Promise<boolean> {
	const r = await pending;
	if (!r.ok) {
		// 401 and 403 are already reported by the global API hooks.
		if (r.error.kind !== 'unauthorized' && r.error.kind !== 'forbidden') toasts.error(`${what} not downloaded: ${r.error.text}`);
		return false;
	}
	let blob: Blob;
	try {
		blob = await r.data.blob();
	} catch (e) {
		toasts.error(`${what} not downloaded: ${String(e)}`);
		return false;
	}
	const name = nameFor(r.data.headers.get('Content-Disposition'));
	saveBlob(blob, name);
	if (r.data.headers.get('X-Truncated') === 'true') toasts.warn(`Saved ${name}, but it was cut at the export limit: narrow the filters to get the rest.`);
	else toasts.success(`Saved ${name}.`);
	return true;
}
