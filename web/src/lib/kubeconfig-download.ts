// Downloads a kubeconfig for the current session and saves it as a file.
import { send } from '#lib/api/client.ts';
import { confirmer } from '#lib/stores/confirm.svelte.ts';
import { toasts } from '#lib/stores/toast.svelte.ts';
import { KUBECONFIG_FILENAME, KUBECONFIG_WARNING, kubeconfigErrorText, kubeconfigPath } from './kubeconfig.ts';

/** Asks for confirmation (credential warning), fetches and saves `kubeconfig.yaml`. Returns whether it saved. */
export async function downloadKubeconfig(ids: readonly number[] = []): Promise<boolean> {
	const ok = await confirmer.confirm({
		title: 'Download kubeconfig',
		message: KUBECONFIG_WARNING,
		confirmLabel: 'Download'
	});
	if (!ok) return false;
	const r = await send('GET', kubeconfigPath(ids), {
		headers: { Accept: 'application/yaml' },
		quiet: true
	});
	if (!r.ok) {
		if (r.error.kind === 'unauthorized') toasts.error('Your session expired: sign in again.');
		else toasts.error(`Kubeconfig not downloaded: ${kubeconfigErrorText(r.error)}`);
		return false;
	}
	let text: string;
	try {
		text = await r.data.text();
	} catch (e) {
		toasts.error(`Kubeconfig not downloaded: ${String(e)}`);
		return false;
	}
	const blob = new Blob([text], { type: 'application/yaml' });
	const href = URL.createObjectURL(blob);
	const a = document.createElement('a');
	a.href = href;
	a.download = KUBECONFIG_FILENAME;
	document.body.append(a);
	a.click();
	a.remove();
	setTimeout(() => URL.revokeObjectURL(href), 1000);
	toasts.success(`Saved ${KUBECONFIG_FILENAME}. Use it with: kubectl --kubeconfig ${KUBECONFIG_FILENAME} get pods`);
	return true;
}
