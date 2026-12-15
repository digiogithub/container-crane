// Pure helpers of the server notification centre (ADR 0016).

export type NotificationLevel = 'info' | 'warning' | 'error';
export type ChannelFormat = 'generic' | 'slack' | 'discord' | 'google_chat';

/** `GET /api/crane/notifications` entry. */
export interface ServerNotification {
	id: number;
	/** Unix seconds. */
	time: number;
	level: NotificationLevel;
	kind: string;
	title: string;
	message: string;
	environmentId: number | null;
	environmentName: string | null;
	link: string | null;
	read: boolean;
}

export interface UnreadState {
	unread: number;
	lastReadId: number;
}

/** `GET /api/crane/notification-channels` entry (the URL is masked). */
export interface NotificationChannel {
	id: number;
	name: string;
	url: string;
	format: ChannelFormat;
	minLevel: NotificationLevel;
	kinds: string[];
	enabled: boolean;
	lastDeliveryAt: number | null;
	lastDeliveryOk: boolean | null;
	lastError: string;
	/** Set on project channels (ADR 0019). */
	projectId?: number | null;
}

export interface ChannelPayload {
	name?: string;
	url?: string;
	format?: ChannelFormat;
	minLevel?: NotificationLevel;
	kinds?: string[];
	enabled?: boolean;
}

export interface ChannelTestResult {
	ok: boolean;
	error: string;
	channel: NotificationChannel;
}

export const LEVELS: { id: NotificationLevel; label: string }[] = [
	{ id: 'info', label: 'Info' },
	{ id: 'warning', label: 'Warning' },
	{ id: 'error', label: 'Error' }
];

export const FORMATS: { id: ChannelFormat; label: string; hint: string }[] = [
	{ id: 'generic', label: 'Generic JSON', hint: 'The whole notification as a JSON object.' },
	{ id: 'slack', label: 'Slack-compatible', hint: '{"text": …} for Slack, Mattermost and Rocket.Chat incoming webhooks.' },
	{ id: 'discord', label: 'Discord-compatible', hint: '{"content": …} for Discord webhooks.' },
	{ id: 'google_chat', label: 'Google Chat', hint: '{"text": …} with a bold headline, for Google Chat space webhooks (Apps & integrations → Webhooks).' }
];

/** Event kinds the server produces. */
export const KINDS: { id: string; label: string }[] = [
	{ id: 'environment.down', label: 'Environment down' },
	{ id: 'environment.up', label: 'Environment reachable again' },
	{ id: 'stack.deploy_failed', label: 'Stack operation failed' },
	{ id: 'stack.auto_update_failed', label: 'Git stack auto-update failed' },
	{ id: 'backup.s3_failed', label: 'Scheduled S3 backup failed' },
	{ id: 'workload.degraded', label: 'Project workload degraded' },
	{ id: 'workload.recovered', label: 'Project workload recovered' },
	{ id: 'job.failed', label: 'Project job failed' }
];

/** Events a project channel can carry. */
export const PROJECT_KINDS = KINDS.filter((k) => k.id.startsWith('environment.') || k.id.startsWith('workload.') || k.id === 'job.failed');

export const kindLabel = (kind: string): string => KINDS.find((k) => k.id === kind)?.label ?? kind;
export const levelLabel = (level: NotificationLevel): string => LEVELS.find((l) => l.id === level)?.label ?? level;

/** Badge text of a count: '' for none, `99+` above 99. */
export const badge = (n: number): string => (n <= 0 ? '' : n > 99 ? '99+' : String(n));

/** Highest id of a list (0 when empty): what "mark all read" marks up to. */
export const newestId = (items: Pick<ServerNotification, 'id'>[]): number => items.reduce((m, n) => Math.max(m, n.id), 0);

/** Appends an older page, dropping duplicates (newest first, ids descending). */
export function mergeOlder<T extends { id: number }>(current: T[], older: T[]): T[] {
	const seen = new Set(current.map((n) => n.id));
	return [...current, ...older.filter((n) => !seen.has(n.id))];
}

/** Only in-app paths are followed (a link never leaves the app). */
export const safeLink = (link: string | null | undefined): string | null => (link && /^\/(?!\/)/.test(link) ? link : null);

/** The channel form, as edited in the UI. */
export interface ChannelForm {
	name: string;
	/** Empty when editing: keep the stored URL. */
	url: string;
	format: ChannelFormat;
	minLevel: NotificationLevel;
	/** Empty: every kind. */
	kinds: string[];
	enabled: boolean;
}

export const emptyChannelForm = (): ChannelForm => ({ name: '', url: '', format: 'generic', minLevel: 'warning', kinds: [], enabled: true });

export const channelForm = (c: NotificationChannel): ChannelForm => ({
	name: c.name,
	url: '',
	format: c.format,
	minLevel: c.minLevel,
	kinds: [...c.kinds],
	enabled: c.enabled
});

/** Validation message, or null when the form can be sent. */
export function validateChannel(f: ChannelForm, editing: boolean): string | null {
	if (!f.name.trim()) return 'Give the channel a name.';
	if (f.name.trim().length > 100) return 'The name is too long (100 characters at most).';
	const url = f.url.trim();
	if (!url && !editing) return 'Give the webhook URL.';
	if (url) {
		let u: URL;
		try {
			u = new URL(url);
		} catch {
			return 'The URL is not valid.';
		}
		if (u.protocol !== 'http:' && u.protocol !== 'https:') return 'Give an http:// or https:// URL.';
		if (u.username || u.password) return 'Credentials in the URL are not supported.';
	}
	return null;
}

/** Request body; the URL is left out when editing without a new one. */
export function channelPayload(f: ChannelForm): ChannelPayload {
	const p: ChannelPayload = { name: f.name.trim(), format: f.format, minLevel: f.minLevel, kinds: [...f.kinds].sort(), enabled: f.enabled };
	if (f.url.trim()) p.url = f.url.trim();
	return p;
}

/** Last delivery, for the channel list. */
export function deliveryStatus(c: Pick<NotificationChannel, 'lastDeliveryAt' | 'lastDeliveryOk' | 'lastError'>): { tone: 'ok' | 'error' | 'none'; text: string } {
	if (c.lastDeliveryAt == null) return { tone: 'none', text: 'Never delivered' };
	const when = new Date(c.lastDeliveryAt * 1000).toLocaleString();
	return c.lastDeliveryOk ? { tone: 'ok', text: `Delivered ${when}` } : { tone: 'error', text: `Failed ${when}: ${c.lastError || 'unknown error'}` };
}
