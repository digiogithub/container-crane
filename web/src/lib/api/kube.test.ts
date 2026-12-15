import { describe, expect, it } from 'vitest';
import { decodeSecretValue, kubectlShellUrl, objectPath, podSocketUrl, presentable, validPodCommand } from './kube';

describe('kube object helpers', () => {
	it('builds object paths', () => {
		expect(objectPath('pods', { name: 'web-1', namespace: 'apps' })).toBe('/api/v1/namespaces/apps/pods/web-1');
		expect(objectPath('deployments', { name: 'web', namespace: 'apps' })).toBe('/apis/apps/v1/namespaces/apps/deployments/web');
		expect(objectPath('ingresses', { name: 'i', namespace: 'a' })).toBe('/apis/networking.k8s.io/v1/namespaces/a/ingresses/i');
		expect(objectPath('nodes', { name: 'n1' })).toBe('/api/v1/nodes/n1');
		expect(objectPath('statefulsets', { name: 'db', namespace: 'a' })).toBe('/apis/apps/v1/namespaces/a/statefulsets/db');
		expect(objectPath('cronjobs', { name: 'c', namespace: 'a' })).toBe('/apis/batch/v1/namespaces/a/cronjobs/c');
		expect(objectPath('jobs', { name: 'j', namespace: 'a' })).toBe('/apis/batch/v1/namespaces/a/jobs/j');
	});

	it('builds the pod websocket URL and validates commands', () => {
		expect(podSocketUrl(2, 'apps', 'web-1', 'nginx', 'bash', { protocol: 'https:', host: 'c.test' })).toBe(
			'wss://c.test/api/websocket/pod?endpointId=2&namespace=apps&podName=web-1&containerName=nginx&command=bash'
		);
		expect(validPodCommand('/bin/sh')).toBe(true);
		expect(validPodCommand('sh -c id')).toBe(false);
		expect(validPodCommand('')).toBe(false);
	});

	it('decodes secret values', () => {
		expect(decodeSecretValue(btoa('s3cr3t'))).toEqual({ text: 's3cr3t', binary: false });
		expect(decodeSecretValue(btoa('\xff\xfe')).binary).toBe(true);
		expect(decodeSecretValue('%%%').binary).toBe(true);
	});

	it('strips managed fields and masks secrets', () => {
		const secret = { kind: 'Secret', metadata: { name: 's', managedFields: [{}] }, data: { password: 'cGFzcw==' } };
		expect(presentable(secret)).toEqual({ kind: 'Secret', metadata: { name: 's' }, data: { password: '••••••' } });
		expect((presentable(secret, true) as { data: Record<string, string> }).data.password).toBe('cGFzcw==');
		expect(secret.metadata.managedFields).toHaveLength(1);
	});
});

describe('kubectlShellUrl', () => {
	it('uses wss on https and carries the environment', () => {
		expect(kubectlShellUrl(3, { protocol: 'https:', host: 'c.test' })).toBe(
			'wss://c.test/api/websocket/kubernetes-shell?endpointId=3'
		);
		expect(kubectlShellUrl(1, { protocol: 'http:', host: 'h:9000' })).toBe('ws://h:9000/api/websocket/kubernetes-shell?endpointId=1');
	});
});
