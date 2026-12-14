# 0006 — Authentication, SSO and the email allow-list

Status: Accepted (2026-12-14)

## Context

Requirements: local users; SSO with **GitHub** and **Google Workspace**; SSO login is
allowed **only for email addresses an administrator pre-authorised**; a per-domain /
per-organisation rule may exist only as a separate, explicit setting; unknown emails
are rejected and **never auto-provisioned**. Existing tooling authenticates with
`POST /api/auth` (username/password → JWT) and with API keys in `X-API-Key`.

## Decision

### Local authentication
- Passwords hashed with **argon2id** (`argon2` crate, OWASP parameters). Imported
  bcrypt hashes from the reference product are accepted and transparently re-hashed
  to argon2id on the next successful login.
- Minimum password length setting (default 12), login rate limiting per IP and per
  username (token bucket in memory), constant-time comparisons.
- Initial admin: created via the first-run UI (time-limited, like the reference
  product's 5-minute window) or `--admin-password-file` / `--admin-password` (hash).

### Sessions
- **JWT** (HS256, `jsonwebtoken`), signing key generated at first start and stored
  encrypted (ADR 0002); default lifetime 8 h, configurable. Claims: `id`, `username`,
  `role`, `scope`, `exp`, plus a per-user `token_version` so logout/role change/
  password change revokes all sessions.
- The web UI receives the token in an **httpOnly, Secure, SameSite=Strict cookie**;
  API clients receive it in the JSON body (`{"jwt": "..."}`) and send
  `Authorization: Bearer`. Cookie-authenticated mutating requests require a CSRF
  header (`X-CSRF-Token`, double-submit).
- **API keys**: random 32-byte keys with a recognisable prefix (`ccr_` for ours), shown
  once, stored as SHA-256 digests, sent as `X-API-Key`. The reference product's keys are
  `ptr_` + base64(32 random bytes) stored as base64(SHA-256(key)); we store the same digest
  form, so imported keys keep working unchanged (ADR 0009).
- The reference UI uses an httpOnly cookie plus Origin / `Sec-Fetch-Site` checks for
  CSRF; we use the same Origin/`Sec-Fetch-Site` checks in addition to SameSite=Strict
  (the double-submit header is then optional).

### SSO (OAuth2 / OIDC)
- **Google**: OpenID Connect (`openidconnect` crate), authorization code + PKCE + nonce.
  Accept only `email_verified = true`. Optional `hd` (hosted domain) check.
- **GitHub**: OAuth2 (`oauth2` crate), scopes `read:user user:email`; read
  `GET /user/emails` and use only **verified** addresses (primary first). Optional org
  membership check (`read:org`) for the org rule.
- **Generic OpenID Connect** (amended 2026-12-14, CRANE-US-0053): one provider `oidc`
  configured by issuer (https only), client id/secret, display name and scopes.
  Endpoints come from `<issuer>/.well-known/openid-configuration` (its `issuer` must
  match; cached one hour). Same code path and checks as Google: code + PKCE + nonce,
  issuer, audience, expiry, and only `email_verified = true` emails are used.
- Callback `GET /api/auth/oauth/{provider}/callback`; state + PKCE verifier kept in a
  short-lived encrypted cookie.

### Allow-list (authorization to log in via SSO)
- Table `sso_identities(email_normalized, provider NULL|github|google, user_id)`.
  An administrator **pre-creates the user** (username, role, teams) and adds one or more
  allowed emails (optionally pinned to a provider). Emails are normalised (trim,
  lowercase; no dot/plus folding, to avoid surprises).
- Login flow: provider returns verified email(s) → exact match on the allow-list →
  log in as the linked user. **No match → HTTP 403 with a neutral message, an auth-log
  entry, and nothing created.** First successful login records the provider subject id
  (`sub` / GitHub user id); later logins must match that subject (protects against an
  email being re-assigned at the provider).
- Domain / org rules live in a **separate table** (`sso_domain_rules`), disabled by
  default, each rule explicit (provider, email domain or GitHub organisation, team the
  approved user joins). Amended 2026-12-14 (CRANE-US-0054): when an enabled rule
  matches a sign-in with no allow-list entry, the attempt is **rejected** and recorded
  as a pending request (`sso_pending`: email, provider, subject, rule); **nothing is
  created**. An administrator approves it (`POST /api/crane/sso/pending/{id}/approve`),
  which creates a standard user without a password, an allow-list entry pinned to that
  provider subject, and the rule's team membership; the user still has no environment
  access until one is granted. Rejecting deletes the request. GitHub is asked for the
  `read:org` scope only while an enabled organisation rule exists.
- SSO users may have no local password; admins can disable local login entirely except
  for a break-glass admin.

## Alternatives

- Delegating auth to an external proxy (oauth2-proxy, Dex): adds a component and does
  not solve the allow-list mapping to our users. Rejected for core; header-based auth
  behind a trusted proxy could be added later.
- Session store in the DB instead of JWT: simpler revocation but breaks
  compatibility with tooling that expects a JWT. JWT + `token_version` covers revocation.
- LDAP/AD: in the reference product; planned after MVP (M3), not part of the brief's MVP.

## Consequences

- No user ever appears without an administrator action (or an explicit, audited rule).
- OAuth client secrets are stored encrypted; settings UI never returns them.
