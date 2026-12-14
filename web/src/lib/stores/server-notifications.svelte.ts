import { notifications } from '#lib/api/notifications.ts';
import type { ApiError } from '#lib/api/client.ts';
import { mergeOlder, newestId, type ServerNotification } from '#lib/notification-center.ts';

/** Unread count poll interval while the tab is visible. */
const POLL_MS = 30_000;
const PAGE = 50;

/** Server notifications (ADR 0016): unread count for the bell and the panel's list. */
class ServerNotifications {
	unread = $state(0);
	items = $state<ServerNotification[]>([]);
	loading = $state(false);
	more = $state(false);
	error = $state<ApiError | null>(null);

	async refreshCount(): Promise<void> {
		const r = await notifications.unreadCount();
		if (r.ok && r.data) this.unread = r.data.unread;
	}

	/** Loads the newest page (and the count). */
	async load(): Promise<void> {
		this.loading = true;
		const r = await notifications.list({ limit: PAGE });
		this.loading = false;
		if (!r.ok) return void (this.error = r.error);
		this.error = null;
		this.items = r.data ?? [];
		this.more = this.items.length === PAGE;
		void this.refreshCount();
	}

	async loadOlder(): Promise<void> {
		const last = this.items.at(-1);
		if (!last || this.loading) return;
		this.loading = true;
		const r = await notifications.list({ limit: PAGE, before: last.id });
		this.loading = false;
		if (!r.ok) return void (this.error = r.error);
		const older = r.data ?? [];
		this.items = mergeOlder(this.items, older);
		this.more = older.length === PAGE;
	}

	async markAllRead(): Promise<void> {
		const upTo = newestId(this.items);
		const r = await notifications.markRead(upTo || undefined);
		if (!r.ok) return;
		this.items = this.items.map((n) => (n.id <= (r.data?.lastReadId ?? upTo) ? { ...n, read: true } : n));
		this.unread = r.data?.unread ?? 0;
	}

	reset(): void {
		this.unread = 0;
		this.items = [];
		this.more = false;
		this.error = null;
	}

	/**
	 * Polls the unread count every 30 s while the tab is visible, and right away when
	 * it becomes visible or gets the focus. Returns the cleanup.
	 */
	startPolling(): () => void {
		let timer: ReturnType<typeof setInterval> | undefined;
		const tick = () => void this.refreshCount();
		const arm = () => {
			clearInterval(timer);
			timer = undefined;
			if (document.visibilityState === 'visible') {
				tick();
				timer = setInterval(tick, POLL_MS);
			}
		};
		arm();
		document.addEventListener('visibilitychange', arm);
		window.addEventListener('focus', tick);
		return () => {
			clearInterval(timer);
			document.removeEventListener('visibilitychange', arm);
			window.removeEventListener('focus', tick);
		};
	}
}

export const serverNotifications = new ServerNotifications();
