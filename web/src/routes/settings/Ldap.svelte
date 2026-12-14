<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { instanceSettings, ldap } from '#lib/api/crane.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { emptyLdapDraft, ldapBody, ldapDraftOf, urlList, validateLdap, type LdapDraft } from './ldap.ts';

	let error = $state<ApiError | null>(null);
	let loaded = $state(false);
	let d = $state<LdapDraft>(emptyLdapDraft());
	let formError = $state<string | null>(null);
	let busy = $state(false);
	let testing = $state(false);
	let testResult = $state<{ ok: boolean; text: string } | null>(null);

	async function load() {
		const r = await instanceSettings.get();
		if (!r.ok) return void (error = r.error);
		error = null;
		d = ldapDraftOf(r.data?.AuthenticationMethod, r.data?.LDAPSettings);
		loaded = true;
	}

	onMount(() => void load());

	async function save(e: SubmitEvent) {
		e.preventDefault();
		formError = null;
		const configured = urlList(d.urls).length > 0;
		if (d.enabled || configured) {
			const msg = validateLdap(d);
			if (msg) return void (formError = msg);
		}
		busy = true;
		const r = await instanceSettings.update({ AuthenticationMethod: d.enabled ? 2 : 1, ...(configured ? { LDAPSettings: ldapBody(d) } : {}) });
		busy = false;
		if (!r.ok) return void (formError = r.error.text);
		d = ldapDraftOf(r.data?.AuthenticationMethod, r.data?.LDAPSettings);
		toasts.success(d.enabled ? 'LDAP sign-in is on.' : 'LDAP settings saved; sign-in uses local accounts.');
	}

	async function test() {
		testResult = null;
		const msg = validateLdap(d);
		if (msg) return void (testResult = { ok: false, text: msg });
		testing = true;
		const r = await ldap.check(ldapBody(d));
		testing = false;
		testResult = r.ok ? { ok: true, text: 'Connected and signed in with the reader account.' } : { ok: false, text: r.error.text };
	}
</script>

{#if error}<ErrorState {error} onretry={load} />{/if}

{#if loaded}
	<section class="card">
		<h2>LDAP directory</h2>
		<p class="muted">
			Users sign in with their directory username and password. Administrators that have a local password keep using it, so the server can never lock them out. Accounts are matched by
			username.
		</p>
		<form class="form" onsubmit={save}>
			<label class="inline"><input type="checkbox" bind:checked={d.enabled} /> Sign in with LDAP</label>

			<label
				>Server URLs
				<span class="hint">One per line, tried in order: ldap://host:389 or ldaps://host:636.</span>
				<textarea class="input mono" rows="2" bind:value={d.urls} placeholder="ldaps://ldap.example.com:636"></textarea>
			</label>
			<label class="inline"><input type="checkbox" bind:checked={d.startTls} /> StartTLS (upgrade ldap:// connections to TLS)</label>
			<label class="inline"><input type="checkbox" bind:checked={d.skipVerify} /> Skip TLS certificate verification (insecure)</label>
			<label
				>CA certificate <span class="hint">PEM, trusted in addition to the system roots. Optional.</span>
				<textarea class="input mono" rows="3" bind:value={d.caCert} placeholder="-----BEGIN CERTIFICATE-----"></textarea>
			</label>

			<label class="inline"><input type="checkbox" bind:checked={d.anonymous} /> Anonymous search (no reader account)</label>
			{#if !d.anonymous}
				<label>Reader DN <input class="input mono" bind:value={d.readerDn} placeholder="cn=reader,dc=example,dc=org" /></label>
				<label
					>Reader password
					<span class="hint">{d.passwordSet ? 'Stored and never shown. Leave empty to keep it (changing the servers or the reader DN needs it again).' : 'Stored encrypted.'}</span>
					<input class="input" type="password" autocomplete="new-password" bind:value={d.password} placeholder={d.passwordSet ? '••••••••' : ''} />
				</label>
			{/if}

			<h3>User search</h3>
			<label>Base DN <input class="input mono" bind:value={d.baseDn} placeholder="ou=people,dc=example,dc=org" /></label>
			<label>Filter <span class="hint">Combined with the username match. Optional.</span><input class="input mono" bind:value={d.filter} /></label>
			<label>Username attribute <span class="hint">uid for OpenLDAP, sAMAccountName for Active Directory.</span><input class="input mono" bind:value={d.usernameAttribute} /></label>

			<h3>Group search</h3>
			<p class="hint">Optional. Users join the teams named like their groups (by the group's cn) when they sign in; memberships are only added.</p>
			<label>Group base DN <input class="input mono" bind:value={d.groupBaseDn} placeholder="ou=groups,dc=example,dc=org" /></label>
			<label>Group filter <input class="input mono" bind:value={d.groupFilter} /></label>
			<label>Membership attribute <span class="hint">member or uniqueMember (user DN), memberUid (username).</span><input class="input mono" bind:value={d.groupAttribute} /></label>

			<label class="inline"><input type="checkbox" bind:checked={d.autoCreate} /> Create users on first sign-in</label>
			<p class="hint">New users get the standard role and no environment access until an administrator grants it. Off: an administrator creates each user first.</p>

			{#if testResult}<p class={testResult.ok ? 'form-ok' : 'form-error'} role="status">{testResult.text}</p>{/if}
			{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
			<div class="btn-row">
				<button class="btn" type="button" disabled={testing} onclick={test}>{testing ? 'Testing…' : 'Test connection'}</button>
				<button class="btn primary" type="submit" disabled={busy}>{busy ? 'Saving…' : 'Save'}</button>
			</div>
		</form>
	</section>
{/if}

<style>
	h3 {
		margin: 8px 0 0;
		font-size: 13px;
	}
	.form-ok {
		color: var(--success, inherit);
	}
</style>
