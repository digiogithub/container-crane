// Pure helpers for the kubeconfig download (`GET /api/kubernetes/config`).
import type { ApiError } from '#lib/api/client.ts';

export const KUBECONFIG_FILENAME = 'kubeconfig.yaml';

/** Request path; no ids means every Kubernetes environment the user can reach. */
export function kubeconfigPath(ids: readonly number[] = []): string {
	if (!ids.length) return '/api/kubernetes/config';
	return `/api/kubernetes/config?${ids.map((id) => `ids[]=${encodeURIComponent(String(id))}`).join('&')}`;
}

/** Human text for a failed download (the server explains the plain-HTTP refusal in `details`). */
export function kubeconfigErrorText(error: Pick<ApiError, 'kind' | 'message' | 'details' | 'status'>): string {
	if (error.status === 404) return 'No Kubernetes environment is available to you.';
	if (error.status === 400 && error.details) {
		const https = /https/i.test(error.details) ? ' Open this page over HTTPS and download it again.' : '';
		return `${error.details.trim().replace(/\.?$/, '.')}${https}`;
	}
	return error.details ? `${error.message}: ${error.details}` : error.message;
}

export const KUBECONFIG_WARNING =
	'The file contains your current session token: anyone who has it acts as you until the session expires or you sign out. ' +
	'For long-lived use (CI, scripts), create an API key in Settings → API keys and put it in the file instead.';
