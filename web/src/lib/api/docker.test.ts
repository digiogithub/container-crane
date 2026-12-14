import { describe, expect, it } from 'vitest';
import { containerName, execSocketUrl, formatPorts, parseImageRef } from './docker';
import { podReady, podRestarts, podStatus, type Pod } from './kube';
import { age, bytes } from '#lib/format.ts';

describe('docker helpers', () => {
	it('parses image references', () => {
		expect(parseImageRef('nginx')).toEqual({ fromImage: 'nginx', tag: 'latest' });
		expect(parseImageRef(' nginx:1.27-alpine ')).toEqual({ fromImage: 'nginx', tag: '1.27-alpine' });
		expect(parseImageRef('registry.local:5000/team/app')).toEqual({ fromImage: 'registry.local:5000/team/app', tag: 'latest' });
		expect(parseImageRef('registry.local:5000/app:2')).toEqual({ fromImage: 'registry.local:5000/app', tag: '2' });
		expect(parseImageRef('alpine@sha256:abc')).toEqual({ fromImage: 'alpine', tag: 'sha256:abc' });
	});

	it('formats names, ports and the exec socket URL', () => {
		expect(containerName({ Names: ['/web'], Id: 'x' })).toBe('web');
		expect(containerName({ Names: [], Id: '0123456789abcdef' })).toBe('0123456789ab');
		expect(
			formatPorts([
				{ IP: '0.0.0.0', PrivatePort: 80, PublicPort: 8080, Type: 'tcp' },
				{ IP: '::', PrivatePort: 80, PublicPort: 8080, Type: 'tcp' },
				{ PrivatePort: 443, Type: 'tcp' }
			])
		).toBe('8080→80/tcp, 443/tcp');
		expect(execSocketUrl(2, 'abc', { protocol: 'https:', host: 'crane.example:9443' })).toBe('wss://crane.example:9443/api/websocket/exec?endpointId=2&id=abc');
		expect(execSocketUrl(1, 'e', { protocol: 'http:', host: 'localhost:5173' })).toMatch(/^ws:\/\/localhost:5173\//);
	});
});

describe('kube helpers', () => {
	const pod = (statuses: NonNullable<Pod['status']>['containerStatuses'], phase = 'Running'): Pod => ({
		metadata: { name: 'p', uid: 'u' },
		spec: { containers: [{ name: 'a', image: 'x' }, { name: 'b', image: 'y' }] },
		status: { phase, containerStatuses: statuses }
	});

	it('derives kubectl-like pod columns', () => {
		const crash = pod([
			{ name: 'a', ready: true, restartCount: 1 },
			{ name: 'b', ready: false, restartCount: 4, state: { waiting: { reason: 'CrashLoopBackOff' } } }
		]);
		expect(podStatus(crash)).toBe('CrashLoopBackOff');
		expect(podRestarts(crash)).toBe(5);
		expect(podReady(crash)).toBe('1/2');
		expect(podStatus(pod([]))).toBe('Running');
		expect(podStatus(pod([], 'Pending'))).toBe('Pending');
	});
});

describe('format', () => {
	it('formats sizes and ages', () => {
		expect(bytes(512)).toBe('512 B');
		expect(bytes(1536)).toBe('1.5 KB');
		expect(bytes(50 * 1024 * 1024)).toBe('50 MB');
		const now = Date.parse('2026-12-14T12:00:00Z');
		expect(age('2026-12-14T11:59:30Z', now)).toBe('30s');
		expect(age(now / 1000 - 7200, now)).toBe('2h');
		expect(age('2026-12-10T12:00:00Z', now)).toBe('4d');
		expect(age(null, now)).toBe('');
	});
});
