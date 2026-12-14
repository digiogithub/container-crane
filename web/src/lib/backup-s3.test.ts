import { describe, expect, it } from 'vitest';
import { endpointProblem, formFrom, payloadFrom, statusLine, type S3BackupSettings, type S3BackupStatus } from './backup-s3';

const settings: S3BackupSettings = {
	enabled: true,
	cronRule: '0 3 * * *',
	s3CompatibleHost: 'https://minio.example',
	region: 'eu-west-1',
	bucketName: 'b',
	prefix: 'crane/',
	accessKeyID: 'AK',
	secretAccessKeySet: true,
	pathStyle: true,
	passwordSet: true,
	keepLast: 7,
	nextRun: null
};

describe('S3 backup helpers', () => {
	it('never sends empty secrets', () => {
		const f = formFrom(settings);
		expect(f.secretAccessKey).toBe('');
		const p = payloadFrom(f);
		expect('secretAccessKey' in p).toBe(false);
		expect('password' in p).toBe(false);
		expect(p.keepLast).toBe(7);
		expect(payloadFrom({ ...f, secretAccessKey: 'new', password: 'pw' })).toMatchObject({ secretAccessKey: 'new', password: 'pw' });
		expect(payloadFrom({ ...f, removePassword: true }).removePassword).toBe(true);
		expect(payloadFrom({ ...f, keepLast: -3 }).keepLast).toBe(0);
	});

	it('defaults the cron rule', () => {
		expect(formFrom({ ...settings, cronRule: '' }).cronRule).toBe('0 3 * * *');
	});

	it('checks endpoints like the server', () => {
		expect(endpointProblem('')).toBeNull();
		expect(endpointProblem('https://s3.example.com')).toBeNull();
		expect(endpointProblem('s3.example.com:9000')).toBeNull();
		expect(endpointProblem('http://127.0.0.1:9000')).toBeNull();
		expect(endpointProblem('http://localhost:9000')).toBeNull();
		expect(endpointProblem('http://[::1]:9000')).toBeNull();
		expect(endpointProblem('http://s3.example.com')).toMatch(/loopback/);
		expect(endpointProblem('ftp://x')).toMatch(/https/);
	});

	it('summarises the last run', () => {
		const base: S3BackupStatus = { Failed: false, TimestampUTC: '', time: 0, ok: false, size: 0, key: '', error: '', trigger: '', pruned: 0, running: false };
		expect(statusLine(null)).toMatch(/No backup/);
		expect(statusLine(base)).toMatch(/No backup/);
		const ok = statusLine({ ...base, time: 1, ok: true, key: 'k.tar.gz', size: 2048, trigger: 'schedule', pruned: 2 });
		expect(ok).toMatch(/scheduled/);
		expect(ok).toMatch(/k\.tar\.gz, 2\.0 KB, 2 old archives removed/);
		expect(statusLine({ ...base, time: 1, error: 'AccessDenied', trigger: 'manual' })).toMatch(/failed.*AccessDenied/);
	});
});
