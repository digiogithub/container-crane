// Notification centre endpoints (ADR 0016).
import { http } from './client';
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

export const notificationChannels = {
	list: () => http.get<NotificationChannel[]>('/api/crane/notification-channels'),
	create: (p: ChannelPayload) => http.post<NotificationChannel>('/api/crane/notification-channels', p),
	update: (id: number, p: ChannelPayload) => http.put<NotificationChannel>(`/api/crane/notification-channels/${id}`, p),
	remove: (id: number) => http.delete(`/api/crane/notification-channels/${id}`),
	test: (id: number) => http.post<ChannelTestResult>(`/api/crane/notification-channels/${id}/test`, {}, { timeout: 20_000 })
};
