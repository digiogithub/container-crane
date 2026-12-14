<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import { auth, sso, teams as teamApi } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { SsoApproval, SsoDomainRule, SsoPendingRequest, Team } from '#lib/api/types.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { age, dateTime } from '#lib/format.ts';
	import { draftOf, emptyDraft, pendingRuleLabel, providerLabel as baseProviderLabel, providerNames, ruleBody, ruleLabel as baseRuleLabel, validateRule, type RuleDraft } from './sso.ts';
	import { ssoPending } from './sso-pending.svelte.ts';

	let rules = $state<SsoDomainRule[]>([]);
	let pending = $state<SsoPendingRequest[]>([]);
	let teamList = $state<Team[]>([]);
	let names = $state<Record<string, string>>({});
	const providerLabel = (p: string | null | undefined) => baseProviderLabel(p, names);
	const ruleLabel = (r: SsoDomainRule) => baseRuleLabel(r, names);
	let error = $state<ApiError | null>(null);
	let pendingError = $state<ApiError | null>(null);

	// Rule dialog
	let ruleOpen = $state(false);
	let editing = $state<SsoDomainRule | null>(null);
	let draft = $state<RuleDraft>(emptyDraft());
	let ruleError = $state<string | null>(null);
	let saving = $state(false);

	// Approve dialog
	let approveOpen = $state(false);
	let approving = $state<SsoPendingRequest | null>(null);
	let username = $state('');
	let approveError = $state<string | null>(null);
	let approved = $state<SsoApproval | null>(null);

	const teamName = (id: number | null | undefined) => (id == null ? '' : (teamList.find((t) => t.Id === id)?.Name ?? `#${id}`));
	const approvedTeam = $derived(approving ? teamName(rules.find((r) => r.id === approving?.rule_id)?.team_id) : '');

	async function loadRules() {
		const [r, t, p] = await Promise.all([sso.rules(), teamApi.list(), auth.providers()]);
		if (p.ok) names = providerNames(p.data?.providers ?? []);
		if (r.ok) {
			rules = r.data ?? [];
			error = null;
		} else error = r.error;
		if (t.ok) teamList = t.data ?? [];
	}

	async function loadPending() {
		const r = await sso.pending();
		if (r.ok) {
			pending = r.data ?? [];
			ssoPending.count = pending.length;
			pendingError = null;
		} else pendingError = r.error;
	}

	onMount(() => {
		void loadRules();
		void loadPending();
	});

	function openCreate() {
		editing = null;
		draft = emptyDraft();
		ruleError = null;
		ruleOpen = true;
	}

	function openEdit(r: SsoDomainRule) {
		editing = r;
		draft = draftOf(r);
		ruleError = null;
		ruleOpen = true;
	}

	function setProvider(p: RuleDraft['provider']) {
		draft.provider = p;
		if (p !== 'github') draft.kind = 'domain';
	}

	async function saveRule(e: SubmitEvent) {
		e.preventDefault();
		ruleError = validateRule(draft);
		if (ruleError) return;
		saving = true;
		const body = ruleBody(draft);
		const r = editing ? await sso.updateRule(editing.id, body) : await sso.createRule(body);
		saving = false;
		if (!r.ok) return void (ruleError = r.error.text);
		toasts.success(editing ? 'Rule updated.' : `Rule added${body.enabled ? '' : ' (disabled)'}.`);
		ruleOpen = false;
		void loadRules();
	}

	async function toggle(r: SsoDomainRule) {
		const res = await sso.updateRule(r.id, ruleBody({ ...draftOf(r), enabled: !r.enabled }));
		if (res.ok) toasts.success(`${ruleLabel(r)}: ${r.enabled ? 'disabled' : 'enabled'}.`);
		void loadRules();
	}

	async function removeRule(r: SsoDomainRule) {
		const n = pending.filter((p) => p.rule_id === r.id).length;
		const extra = n ? ` Its ${n} pending request${n === 1 ? '' : 's'} will be dropped too.` : '';
		if (!(await confirmer.confirm({ title: 'Delete rule', message: `${ruleLabel(r)} will no longer create sign-in requests.${extra}`, confirmLabel: 'Delete', danger: true }))) return;
		const res = await sso.removeRule(r.id);
		if (res.ok) toasts.success('Rule deleted.');
		void loadRules();
		void loadPending();
	}

	function openApprove(p: SsoPendingRequest) {
		approving = p;
		username = p.email;
		approveError = null;
		approved = null;
		approveOpen = true;
	}

	async function approve(e: SubmitEvent) {
		e.preventDefault();
		if (!approving) return;
		approveError = null;
		const r = await sso.approve(approving.id, username.trim() || null);
		if (!r.ok) return void (approveError = r.error.text);
		approved = r.data;
		toasts.success(`${approving.email} approved as ${r.data.username}.`);
		void loadPending();
	}

	async function reject(p: SsoPendingRequest) {
		if (
			!(await confirmer.confirm({
				title: 'Reject sign-in request',
				message: `${p.email} will not get an account. If they sign in again and still match a rule, a new request appears.`,
				confirmLabel: 'Reject',
				danger: true
			}))
		)
			return;
		const r = await sso.reject(p.id);
		if (r.ok) toasts.success(`Request from ${p.email} rejected.`);
		void loadPending();
	}
</script>

<section class="card">
	<h2>Pending sign-in requests {#if pending.length}<Badge tone="warn">{pending.length}</Badge>{/if}</h2>
	<p class="muted">People whose sign-in matched a domain or organisation rule. Approving creates a standard user without a password and without access to any environment.</p>
	{#if pendingError}<ErrorState error={pendingError} onretry={loadPending} />{/if}
	{#if pending.length}
		<table class="simple">
			<thead><tr><th>Email</th><th>Provider</th><th>Rule</th><th>Requested</th><th>Last seen</th><th></th></tr></thead>
			<tbody>
				{#each pending as p (p.id)}
					<tr>
						<td>{p.email}</td>
						<td>{providerLabel(p.provider)}</td>
						<td>{pendingRuleLabel(rules, p.rule_id, names)}</td>
						<td title={dateTime(p.requested_at)}>{age(p.requested_at)} ago</td>
						<td title={dateTime(p.last_seen)}>{age(p.last_seen)} ago</td>
						<td>
							<span class="row-actions">
								<button class="btn small primary" type="button" onclick={() => openApprove(p)}>Approve</button>
								<button class="btn small" type="button" onclick={() => reject(p)}>Reject</button>
							</span>
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	{:else if !pendingError}
		<p class="muted">No requests waiting.</p>
	{/if}
</section>

<section class="card">
	<div class="head">
		<h2>Domain and organisation rules</h2>
		<button class="btn" type="button" onclick={openCreate}>Add rule</button>
	</div>
	<p class="muted">
		A rule lets people who are not on the allow-list ask for an account: a sign-in with a verified email in the domain, or a GitHub sign-in by a member of the
		organisation. A match never grants access by itself: it creates a request that an administrator approves or rejects. With an enabled GitHub organisation rule, GitHub
		sign-in also asks for the <code>read:org</code> permission.
	</p>
	{#if error}<ErrorState {error} onretry={loadRules} />{/if}
	{#if rules.length}
		<table class="simple">
			<thead><tr><th>Provider</th><th>Matches</th><th>Team</th><th>Status</th><th></th></tr></thead>
			<tbody>
				{#each rules as r (r.id)}
					<tr>
						<td>{providerLabel(r.provider)}</td>
						<td>{r.org ? `organisation ${r.org}` : `@${r.domain}`}</td>
						<td>{teamName(r.team_id) || '—'}</td>
						<td>{#if r.enabled}<Badge tone="ok">enabled</Badge>{:else}<Badge>disabled</Badge>{/if}</td>
						<td>
							<span class="row-actions">
								<button class="btn small" type="button" onclick={() => toggle(r)}>{r.enabled ? 'Disable' : 'Enable'}</button>
								<button class="btn small" type="button" onclick={() => openEdit(r)}>Edit</button>
								<button class="btn small" type="button" onclick={() => removeRule(r)}>Delete</button>
							</span>
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	{:else if !error}
		<p class="muted">No rules: only allow-listed emails can sign in with single sign-on.</p>
	{/if}
</section>

<Modal bind:open={ruleOpen} title={editing ? 'Edit rule' : 'Add rule'}>
	<form id="sso-rule-form" class="form" onsubmit={saveRule}>
		<label
			>Provider
			<select class="input" value={draft.provider} onchange={(e) => setProvider(e.currentTarget.value as RuleDraft['provider'])}>
				<option value="google">Google</option>
				<option value="github">GitHub</option>
				<option value="oidc">{providerLabel('oidc')}</option>
			</select>
		</label>
		{#if draft.provider === 'github'}
			<label
				>Match
				<select class="input" bind:value={draft.kind}>
					<option value="domain">Verified email domain</option>
					<option value="org">GitHub organisation membership</option>
				</select>
			</label>
		{/if}
		{#if draft.kind === 'org'}
			<label
				>Organisation <span class="hint">The organisation login, as in github.com/<em>acme</em>. Sign-in will ask for the <code>read:org</code> permission.</span>
				<input class="input" bind:value={draft.value} placeholder="acme" autocomplete="off" />
			</label>
		{:else}
			<label
				>Email domain <span class="hint">Verified emails ending in @domain match.</span>
				<input class="input" bind:value={draft.value} placeholder="example.com" autocomplete="off" />
			</label>
		{/if}
		<label
			>Team <span class="hint">Approved users join this team; grant the team environment access to give them a starting point.</span>
			<select class="input" bind:value={draft.teamId}>
				<option value={null}>No team</option>
				{#each teamList as t (t.Id)}<option value={t.Id}>{t.Name}</option>{/each}
			</select>
		</label>
		<label class="inline"><input type="checkbox" bind:checked={draft.enabled} /> Enabled</label>
		<p class="muted small">A match only creates a request; an administrator still has to approve it.</p>
		{#if ruleError}<p class="form-error" role="alert">{ruleError}</p>{/if}
	</form>
	{#snippet actions()}
		<button class="btn" type="button" onclick={() => (ruleOpen = false)}>Cancel</button>
		<button class="btn primary" type="submit" form="sso-rule-form" disabled={saving}>{editing ? 'Save' : 'Add'}</button>
	{/snippet}
</Modal>

<Modal bind:open={approveOpen} title={approved ? 'Request approved' : 'Approve sign-in request'}>
	{#if approved}
		<p>
			<strong>{approved.username}</strong> can now sign in with {providerLabel(approving?.provider)}. The account has no environment access of its own yet{#if approvedTeam}; it
				joined the team <strong>{approvedTeam}</strong> and gets whatever that team can reach{/if}.
		</p>
		<p><a href="/settings?tab=access" onclick={() => (approveOpen = false)}>Grant environment access</a> to the user or their team.</p>
	{:else if approving}
		<form id="sso-approve-form" class="form" onsubmit={approve}>
			<p class="muted">
				{approving.email} ({providerLabel(approving.provider)}) matched the rule “{pendingRuleLabel(rules, approving.rule_id, names)}”. A standard user without a password is created, bound to this {providerLabel(
					approving.provider
				)} account.
			</p>
			<label>Username <input class="input" bind:value={username} required autocomplete="off" /></label>
			{#if approveError}<p class="form-error" role="alert">{approveError}</p>{/if}
		</form>
	{/if}
	{#snippet actions()}
		{#if approved}
			<button class="btn" type="button" onclick={() => (approveOpen = false)}>Close</button>
		{:else}
			<button class="btn" type="button" onclick={() => (approveOpen = false)}>Cancel</button>
			<button class="btn primary" type="submit" form="sso-approve-form">Approve</button>
		{/if}
	{/snippet}
</Modal>

<style>
	.head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 12px;
	}
	.head h2 {
		margin: 0 0 12px;
	}
	.small {
		font-size: 12px;
		margin: 0;
	}
	h2 :global(.badge) {
		margin-left: 6px;
		vertical-align: middle;
	}
</style>
