// Backups to S3-compatible storage: types and form helpers (ADR 0013).
import { bytes } from '#lib/format.ts';

/** `GET /api/backup/s3/settings`: secrets are never returned, only whether they are set. */
export interface S3BackupSettings {
	enabled: boolean;
	cronRule: string;
	s3CompatibleHost: string;
	region: string;
	bucketName: string;
	prefix: string;
	accessKeyID: string;
	secretAccessKeySet: boolean;
	pathStyle: boolean;
	passwordSet: boolean;
	keepLast: number;
	nextRun: number | null;
}

/** `PUT /api/backup/s3/settings`: an absent or empty secret keeps the stored one. */
export interface S3BackupSettingsUpdate {
	enabled: boolean;
	cronRule: string;
	s3CompatibleHost: string;
	region: string;
	bucketName: string;
	prefix: string;
	accessKeyID: string;
	secretAccessKey?: string;
	pathStyle: boolean;
	password?: string;
	removePassword?: boolean;
	keepLast: number;
}

/** `GET /api/backup/s3/status` (and the result of `execute`). */
export interface S3BackupStatus {
	Failed: boolean;
	TimestampUTC: string;
	time: number;
	ok: boolean;
	size: number;
	key: string;
	error: string;
	trigger: string;
	pruned: number;
	running: boolean;
}

export interface S3Archive {
	key: string;
	size: number;
	lastModified: string;
}

/** Form state for the settings form: secrets start empty ("keep"). */
export interface S3Form {
	enabled: boolean;
	cronRule: string;
	endpoint: string;
	region: string;
	bucket: string;
	prefix: string;
	accessKeyId: string;
	secretAccessKey: string;
	pathStyle: boolean;
	password: string;
	removePassword: boolean;
	keepLast: number;
}

export function formFrom(s: S3BackupSettings): S3Form {
	return {
		enabled: s.enabled,
		cronRule: s.cronRule || '0 3 * * *',
		endpoint: s.s3CompatibleHost,
		region: s.region,
		bucket: s.bucketName,
		prefix: s.prefix,
		accessKeyId: s.accessKeyID,
		secretAccessKey: '',
		pathStyle: s.pathStyle,
		password: '',
		removePassword: false,
		keepLast: s.keepLast
	};
}

/** Payload for the form; empty secrets are left out so the stored ones stay. */
export function payloadFrom(f: S3Form): S3BackupSettingsUpdate {
	const p: S3BackupSettingsUpdate = {
		enabled: f.enabled,
		cronRule: f.cronRule.trim(),
		s3CompatibleHost: f.endpoint.trim(),
		region: f.region.trim(),
		bucketName: f.bucket.trim(),
		prefix: f.prefix.trim(),
		accessKeyID: f.accessKeyId.trim(),
		pathStyle: f.pathStyle,
		keepLast: Math.max(0, Math.floor(Number(f.keepLast) || 0))
	};
	if (f.secretAccessKey) p.secretAccessKey = f.secretAccessKey;
	if (f.password) p.password = f.password;
	else if (f.removePassword) p.removePassword = true;
	return p;
}

/** Client-side check of the endpoint rule the server enforces: https, or http on loopback. */
export function endpointProblem(raw: string): string | null {
	const v = raw.trim();
	if (!v) return null;
	let url: URL;
	try {
		url = new URL(v.includes('://') ? v : `https://${v}`);
	} catch {
		return 'Not a valid URL.';
	}
	if (url.protocol === 'https:') return null;
	if (url.protocol !== 'http:') return 'Use an https:// URL.';
	const host = url.hostname.replace(/^\[|\]$/g, '');
	const loopback = host === 'localhost' || host.endsWith('.localhost') || host === '::1' || /^127\./.test(host);
	return loopback ? null : 'Plain http is only allowed on loopback; use https://.';
}

/** One-line summary of the last run. */
export function statusLine(s: S3BackupStatus | null): string {
	if (!s || !s.time) return 'No backup to S3 has run yet.';
	const when = new Date(s.time * 1000).toLocaleString();
	const how = s.trigger === 'schedule' ? 'scheduled' : 'manual';
	if (!s.ok) return `Last ${how} backup failed (${when}): ${s.error}`;
	const pruned = s.pruned ? `, ${s.pruned} old archive${s.pruned === 1 ? '' : 's'} removed` : '';
	const warn = s.error ? ` (${s.error})` : '';
	return `Last ${how} backup ${when}: ${s.key}, ${bytes(s.size)}${pruned}${warn}`;
}
