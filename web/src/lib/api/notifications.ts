// Notification centre endpoints (ADR 0016).
import { http, type RequestOptions } from './client';
import type {
	ChannelPayload,
	ChannelTestResult,
	NotificationChannel,
	NotificationLevel,
	ServerNotification,
	UnreadState
} from '#lib/notification-center.ts';

export interface NotificationQuery {
	before?: number;
	limit?: number;
	unread?: boolean;
	/** Minimum level. */
	level?: NotificationLevel;
}

export const notifications = {
	list: (q: NotificationQuery = {}) => http.get<ServerNotification[]>('/api/crane/notifications', { query: { ...q } }),
	/** Quiet: a background poll must not raise toasts. */
	unreadCount: () => http.get<UnreadState>('/api/crane/notifications/unread-count', { quiet: true }),
	/** Marks everything up to `upTo` read (everything when omitted). */
	markRead: (upTo?: number) => http.post<UnreadState>('/api/crane/notifications/read', upTo === undefined ? {} : { upTo })
};

/** CRUD of a set of channels: the global ones, or one project's. */
export type ChannelApi = typeof notificationChannels;

/** The alert channels of project `id` (administrators and team leaders with access). */
export const projectChannels = (id: number): ChannelApi => {
	const base = `/api/crane/projects/${id}/channels`;
	return {
		list: () => http.get<NotificationChannel[]>(base),
		create: (p: ChannelPayload) => http.post<NotificationChannel>(base, p),
		update: (cid: number, p: ChannelPayload) => http.put<NotificationChannel>(`${base}/${cid}`, p),
		remove: (cid: number) => http.delete(`${base}/${cid}`),
		test: (cid: number) => http.post<ChannelTestResult>(`${base}/${cid}/test`, {}, { timeout: 20_000 })
	};
};

/** A project whose alert channels the caller manages. */
export interface ManagedProject {
	id: number;
	name: string;
	environmentId: number;
	/** Namespaces the caller's channels receive alerts for. */
	namespaces: string[];
}

export const managedProjects = (o?: RequestOptions) => http.get<ManagedProject[]>('/api/crane/projects/managed', o);

export const notificationChannels = {
	list: () => http.get<NotificationChannel[]>('/api/crane/notification-channels'),
	create: (p: ChannelPayload) => http.post<NotificationChannel>('/api/crane/notification-channels', p),
	update: (id: number, p: ChannelPayload) => http.put<NotificationChannel>(`/api/crane/notification-channels/${id}`, p),
	remove: (id: number) => http.delete(`/api/crane/notification-channels/${id}`),
	test: (id: number) => http.post<ChannelTestResult>(`/api/crane/notification-channels/${id}/test`, {}, { timeout: 20_000 })
};
