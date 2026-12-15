<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { notificationChannels, type ChannelApi } from '#lib/api/notifications.ts';
	import type { Snippet } from 'svelte';
	import {
		FORMATS,
		KINDS,
		LEVELS,
		channelForm,
		channelPayload,
		deliveryStatus,
		emptyChannelForm,
		kindLabel,
		levelLabel,
		validateChannel,
		type ChannelForm,
		type NotificationChannel
	} from '#lib/notification-center.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	interface Props {
		/** Defaults to the global channels. */
		api?: ChannelApi;
		title?: string;
		/** Replaces the default description. */
		intro?: Snippet;
		/** Event kinds offered. */
		kinds?: { id: string; label: string }[];
		urlHint?: string;
	}
	let { api = notificationChannels, title = 'Notification channels', intro, kinds = KINDS, urlHint }: Props = $props();

	let channels = $state<NotificationChannel[] | null>(null);
	let error = $state<ApiError | null>(null);
	/** Channel being edited (null: adding a new one). */
	let editing = $state<NotificationChannel | null>(null);
	let form = $state<ChannelForm>(emptyChannelForm());
	let formError = $state<string | null>(null);
	let busy = $state(false);
	let testing = $state<number | null>(null);

	async function load() {
		const r = await api.list();
		if (r.ok) {
			channels = r.data ?? [];
			error = null;
		} else error = r.error;
	}

	onMount(() => void load());

	function edit(c: NotificationChannel) {
		editing = c;
		form = channelForm(c);
		formError = null;
	}

	function cancel() {
		editing = null;
		form = emptyChannelForm();
		formError = null;
	}

	function toggleKind(kind: string, on: boolean) {
		form.kinds = on ? [...form.kinds.filter((k) => k !== kind), kind] : form.kinds.filter((k) => k !== kind);
	}

	async function save(e: SubmitEvent) {
		e.preventDefault();
		formError = validateChannel(form, editing !== null);
		if (formError) return;
		busy = true;
		const p = channelPayload(form);
		const r = editing ? await api.update(editing.id, p) : await api.create(p);
		busy = false;
		if (!r.ok) return void (formError = r.error.text);
		toasts.success(editing ? `Channel ${p.name} saved.` : `Channel ${p.name} added.`);
		cancel();
		void load();
	}

	async function setEnabled(c: NotificationChannel, enabled: boolean) {
		const r = await api.update(c.id, { enabled });
		if (r.ok) toasts.success(`Channel ${c.name} ${enabled ? 'enabled' : 'disabled'}.`);
		void load();
	}

	async function test(c: NotificationChannel) {
		testing = c.id;
		const r = await api.test(c.id);
		testing = null;
		if (!r.ok) return;
		if (r.data?.ok) toasts.success(`Test message sent to ${c.name}.`);
		else toasts.error(`Sending to ${c.name} failed: ${r.data?.error || 'unknown error'}`);
		void load();
	}

	async function remove(c: NotificationChannel) {
		if (!(await confirmer.confirm({ title: 'Delete channel', message: `Delete the channel ${c.name}? Notifications stop being sent to it.`, confirmLabel: 'Delete', danger: true }))) return;
		const r = await api.remove(c.id);
		if (r.ok) toasts.success(`Channel ${c.name} deleted.`);
		if (editing?.id === c.id) cancel();
		void load();
	}
</script>

{#if error}<ErrorState {error} onretry={load} />{/if}

<section class="card">
	<h2>{title}</h2>
	{#if intro}{@render intro()}{:else}<p class="muted">
		Webhooks that receive server events (environments going down or coming back, failed stack deployments and git auto-updates, failed scheduled backups). Every user sees the events of their environments under the bell; channels forward them to a chat or another system. The URL is stored encrypted and only its host is shown. Project channels, set up by team leaders, appear here too.
	</p>{/if}
	{#if channels && channels.length}
		<table class="simple">
			<thead><tr><th>Name</th><th>URL</th><th>Format</th><th>Sends</th><th>Last delivery</th><th></th></tr></thead>
			<tbody>
				{#each channels as c (c.id)}
					{@const status = deliveryStatus(c)}
					<tr class:disabled={!c.enabled}>
						<td class="name">{c.name}{#if c.projectId && api === notificationChannels} <span class="muted">(project)</span>{/if}{#if !c.enabled} <span class="muted">(disabled)</span>{/if}</td>
						<td class="mono url" title={c.url}>{c.url}</td>
						<td>{FORMATS.find((f) => f.id === c.format)?.label ?? c.format}</td>
						<td>{levelLabel(c.minLevel)} and above{#if c.kinds.length}; {c.kinds.map(kindLabel).join(', ')}{/if}</td>
						<td class={status.tone}>{status.text}</td>
						<td class="btn-row">
							<button class="btn small" type="button" disabled={testing === c.id} onclick={() => test(c)}>{testing === c.id ? 'Sending…' : 'Test'}</button>
							<button class="btn small" type="button" onclick={() => setEnabled(c, !c.enabled)}>{c.enabled ? 'Disable' : 'Enable'}</button>
							<button class="btn small" type="button" onclick={() => edit(c)}>Edit</button>
							<button class="btn small" type="button" onclick={() => remove(c)}>Delete</button>
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	{:else if channels}
		<p class="muted">No channel yet.</p>
	{/if}
</section>

<section class="card">
	<h2>{editing ? `Edit ${editing.name}` : 'Add a channel'}</h2>
	<form class="form" onsubmit={save}>
		<label>Name <input class="input" required maxlength="100" bind:value={form.name} placeholder="ops-chat" /></label>
		<label
			>Webhook URL
			<span class="hint">{editing ? `Stored: ${editing.url} Leave empty to keep it.` : (urlHint ?? 'It may contain a token: it is stored encrypted.')}</span>
			<input class="input mono" type="url" required={!editing} bind:value={form.url} placeholder="https://hooks.example.com/services/…" autocomplete="off" />
		</label>
		<label
			>Format
			<select class="input" bind:value={form.format}>
				{#each FORMATS as f (f.id)}<option value={f.id}>{f.label}</option>{/each}
			</select>
			<span class="hint">{FORMATS.find((f) => f.id === form.format)?.hint}</span>
		</label>
		<label
			>Minimum level
			<select class="input" bind:value={form.minLevel}>
				{#each LEVELS as l (l.id)}<option value={l.id}>{l.label}</option>{/each}
			</select>
		</label>
		<fieldset>
			<legend>Events <span class="hint">None selected: every event.</span></legend>
			{#each kinds as k (k.id)}
				<label class="check"
					><input type="checkbox" checked={form.kinds.includes(k.id)} onchange={(e) => toggleKind(k.id, e.currentTarget.checked)} />
					{k.label}</label
				>
			{/each}
		</fieldset>
		<label class="check"><input type="checkbox" bind:checked={form.enabled} /> Enabled</label>
		{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
		<div class="btn-row">
			<button class="btn primary" type="submit" disabled={busy}>{busy ? 'Saving…' : editing ? 'Save channel' : 'Add channel'}</button>
			{#if editing}<button class="btn" type="button" onclick={cancel}>Cancel</button>{/if}
		</div>
	</form>
</section>

<style>
	tr.disabled td:not(.btn-row) {
		opacity: 0.6;
	}
	th,
	td.name,
	td.btn-row {
		white-space: nowrap;
	}
	td.url {
		max-width: 220px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	td.ok {
		color: var(--ok);
	}
	td.error {
		color: var(--danger);
	}
	fieldset {
		border: 1px solid var(--border);
		border-radius: 8px;
		padding: 8px 12px;
		display: grid;
		gap: 4px;
	}
	.check {
		display: flex;
		align-items: center;
		gap: 6px;
		font-weight: normal;
	}
</style>
