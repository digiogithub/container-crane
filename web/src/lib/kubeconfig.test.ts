import { describe, expect, it } from 'vitest';
import { kubeconfigErrorText, kubeconfigPath } from './kubeconfig';

describe('kubeconfig helpers', () => {
	it('builds the request path', () => {
		expect(kubeconfigPath()).toBe('/api/kubernetes/config');
		expect(kubeconfigPath([3, 4])).toBe('/api/kubernetes/config?ids[]=3&ids[]=4');
	});

	it('explains failures', () => {
		const http = {
			kind: 'invalid' as const,
			status: 400,
			message: 'Invalid request payload',
			details: 'kubectl needs HTTPS: download the kubeconfig over https:// (port 9443) or set --public-url'
		};
		expect(kubeconfigErrorText(http)).toBe('kubectl needs HTTPS: download the kubeconfig over https:// (port 9443) or set --public-url. Open this page over HTTPS and download it again.');
		expect(kubeconfigErrorText({ kind: 'not_found', status: 404, message: 'x' })).toMatch(/No Kubernetes/);
		expect(
			kubeconfigErrorText({
				kind: 'server',
				status: 500,
				message: 'Boom',
				details: 'disk'
			})
		).toBe('Boom: disk');
		expect(kubeconfigErrorText({ kind: 'offline', message: 'Server unreachable' })).toBe('Server unreachable');
	});
});
