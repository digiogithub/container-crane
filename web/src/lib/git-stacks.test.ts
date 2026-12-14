import { describe, expect, it } from 'vitest';
import {
	emptyGitForm,
	gitFormFromStack,
	gitFormProblem,
	gitSettingsPayload,
	intervalProblem,
	isGitStack,
	newWebhookId,
	parseInterval,
	repoPathProblem,
	repoUrlProblem,
	repositoryPayload,
	shortCommit,
	webhookUrl
} from './git-stacks';

describe('git stack helpers', () => {
	it('parses intervals like the server', () => {
		expect(parseInterval('5m')).toBe(300);
		expect(parseInterval('1h30m')).toBe(5400);
		expect(parseInterval('90s')).toBe(90);
		expect(parseInterval('5')).toBeNull();
		expect(parseInterval('5d')).toBeNull();
		expect(parseInterval('')).toBeNull();
		expect(intervalProblem('30s')).toMatch(/at least 1m/);
		expect(intervalProblem('1m')).toBeNull();
		expect(intervalProblem('soon')).toMatch(/5m/);
	});

	it('validates URLs and paths', () => {
		expect(repoUrlProblem('https://github.com/o/r.git')).toBeNull();
		expect(repoUrlProblem('http://127.0.0.1:8000/r.git')).toBeNull();
		expect(repoUrlProblem('git@github.com:o/r.git')).toMatch(/http/);
		expect(repoUrlProblem('')).toMatch(/URL/);
		expect(repoPathProblem('deploy/compose.yml')).toBeNull();
		for (const bad of ['', '/etc/passwd', '../x.yml', 'a//b', './a.yml', '.git/config', 'a\\b']) expect(repoPathProblem(bad)).not.toBeNull();
	});

	it('builds the compose repository payload', () => {
		const f = {
			...emptyGitForm(),
			url: ' https://g/r.git ',
			polling: true,
			interval: '10m',
			webhook: 'abc'
		};
		const body = repositoryPayload('docker', f, 'web', {
			env: [{ name: 'A', value: '1' }]
		});
		expect(body).toEqual({
			Name: 'web',
			ComposeFile: 'docker-compose.yml',
			Env: [{ name: 'A', value: '1' }],
			RepositoryURL: 'https://g/r.git',
			RepositoryReferenceName: 'refs/heads/main',
			RepositoryAuthentication: false,
			TLSSkipVerify: false,
			AutoUpdate: { Interval: '10m', Webhook: 'abc', ForcePullImage: false }
		});
	});

	it('adds the Swarm cluster ID for Swarm stacks', () => {
		const f = { ...emptyGitForm(), url: 'https://g/r.git' };
		expect(repositoryPayload('docker', f, 'web', { swarmId: 'cluster1' })).toMatchObject({ Name: 'web', SwarmID: 'cluster1', ComposeFile: 'docker-compose.yml' });
		expect(repositoryPayload('docker', f, 'web')).not.toHaveProperty('SwarmID');
	});

	it('builds the Kubernetes repository payload with credentials and no auto-update', () => {
		const f = {
			...emptyGitForm(),
			url: 'https://g/r.git',
			path: 'k8s/app.yaml',
			auth: true,
			username: 'u',
			password: 'p'
		};
		const body = repositoryPayload('kubernetes', f, 'app', { namespace: '' });
		expect(body).toMatchObject({
			StackName: 'app',
			Namespace: 'default',
			ManifestFile: 'k8s/app.yaml',
			RepositoryUsername: 'u',
			RepositoryPassword: 'p',
			AutoUpdate: null
		});
		expect(body).not.toHaveProperty('Name');
		expect(body).not.toHaveProperty('Env');
	});

	it('checks the form', () => {
		const f = { ...emptyGitForm(), url: 'https://g/r.git' };
		expect(gitFormProblem(f, true)).toBeNull();
		expect(gitFormProblem({ ...f, auth: true }, true)).toMatch(/password/);
		expect(gitFormProblem({ ...f, auth: true }, false)).toBeNull();
		expect(gitFormProblem({ ...f, polling: true, interval: '10' }, false)).toMatch(/interval/);
	});

	it('round-trips settings and keeps the password when blank', () => {
		const stack = {
			GitConfig: {
				URL: 'https://g/r.git',
				ReferenceName: 'refs/heads/dev',
				ConfigFilePath: 'c.yml',
				ConfigHash: '0123456789abcdef',
				TLSSkipVerify: true,
				Authentication: { Username: 'bot', Password: '' }
			},
			AutoUpdate: {
				Interval: '',
				Webhook: 'w-1',
				ForcePullImage: true,
				ForceUpdate: false
			},
			Webhook: 'w-1'
		};
		const f = gitFormFromStack(stack);
		expect(f).toMatchObject({
			reference: 'refs/heads/dev',
			auth: true,
			username: 'bot',
			password: '',
			polling: false,
			webhook: 'w-1',
			forcePull: true,
			skipTls: true
		});
		const body = gitSettingsPayload(f);
		expect(body).toEqual({
			RepositoryReferenceName: 'refs/heads/dev',
			RepositoryAuthentication: true,
			RepositoryUsername: 'bot',
			TLSSkipVerify: true,
			AutoUpdate: { Interval: '', Webhook: 'w-1', ForcePullImage: true }
		});
		expect(gitSettingsPayload({ ...f, auth: false })).not.toHaveProperty('RepositoryUsername');
		expect(isGitStack(stack)).toBe(true);
		expect(isGitStack({ GitConfig: null })).toBe(false);
	});

	it('formats webhook URLs and commits', () => {
		expect(webhookUrl('https://crane.example.com/', 'abc')).toBe('https://crane.example.com/api/stacks/webhooks/abc');
		expect(newWebhookId(() => 'fixed')).toBe('fixed');
		expect(newWebhookId()).toMatch(/^[0-9a-f-]{36}$/);
		expect(shortCommit('0123456789abcdef')).toBe('0123456');
		expect(shortCommit(undefined)).toBe('');
	});
});
