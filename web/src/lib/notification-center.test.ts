import { describe, expect, it } from 'vitest';
import {
	badge,
	channelForm,
	channelPayload,
	deliveryStatus,
	emptyChannelForm,
	kindLabel,
	mergeOlder,
	newestId,
	safeLink,
	validateChannel,
	type NotificationChannel
} from './notification-center';

const channel: NotificationChannel = {
	id: 1,
	name: 'ops',
	url: 'https://hooks.example.com/…',
	format: 'slack',
	minLevel: 'error',
	kinds: ['environment.down'],
	enabled: true,
	lastDeliveryAt: null,
	lastDeliveryOk: null,
	lastError: ''
};

describe('notification centre helpers', () => {
	it('formats badges', () => {
		expect([badge(0), badge(5), badge(100)]).toEqual(['', '5', '99+']);
	});

	it('finds the newest id and merges older pages', () => {
		expect(newestId([])).toBe(0);
		expect(newestId([{ id: 3 }, { id: 9 }, { id: 4 }])).toBe(9);
		expect(mergeOlder([{ id: 5 }, { id: 4 }], [{ id: 4 }, { id: 2 }])).toEqual([{ id: 5 }, { id: 4 }, { id: 2 }]);
	});

	it('follows in-app links only', () => {
		expect(safeLink('/stacks/3')).toBe('/stacks/3');
		expect(safeLink('//evil.example')).toBeNull();
		expect(safeLink('https://evil.example')).toBeNull();
		expect(safeLink(null)).toBeNull();
	});

	it('labels kinds', () => {
		expect(kindLabel('environment.down')).toBe('Environment down');
		expect(kindLabel('custom.kind')).toBe('custom.kind');
	});

	it('validates the channel form', () => {
		const f = emptyChannelForm();
		expect(validateChannel(f, false)).toMatch(/name/);
		f.name = 'ops';
		expect(validateChannel(f, false)).toMatch(/URL/);
		expect(validateChannel(f, true)).toBeNull();
		f.url = 'ftp://x/y';
		expect(validateChannel(f, false)).toMatch(/http/);
		f.url = 'https://u:p@x/y';
		expect(validateChannel(f, false)).toMatch(/Credentials/);
		f.url = 'https://hooks.example.com/T/B/token';
		expect(validateChannel(f, false)).toBeNull();
	});

	it('builds payloads, keeping the stored URL when editing', () => {
		const edit = channelForm(channel);
		expect(edit.url).toBe('');
		expect(channelPayload(edit)).toEqual({ name: 'ops', format: 'slack', minLevel: 'error', kinds: ['environment.down'], enabled: true });
		expect(channelPayload({ ...edit, url: ' https://h/x ' }).url).toBe('https://h/x');
	});

	it('describes the last delivery', () => {
		expect(deliveryStatus(channel)).toEqual({ tone: 'none', text: 'Never delivered' });
		expect(deliveryStatus({ ...channel, lastDeliveryAt: 1, lastDeliveryOk: true }).tone).toBe('ok');
		const failed = deliveryStatus({ ...channel, lastDeliveryAt: 1, lastDeliveryOk: false, lastError: 'HTTP 500' });
		expect(failed.tone).toBe('error');
		expect(failed.text).toContain('HTTP 500');
	});
});
