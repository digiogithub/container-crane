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

### LDAP (amended 2026-12-14, CRANE-US-0053)
- `AuthenticationMethod` (runtime setting, `PUT /api/settings`): 1 internal (default) or
  2 LDAP. 3 (OAuth) is refused: OAuth/OIDC SSO is configured with server flags and runs
  alongside either method. LDAP can be switched on only with complete settings (servers,
  reader DN and password or anonymous search, a user search).
- Settings are the compatible `LDAPSettings` shape, stored as one record; the reader
  password is a row of the encrypted `secrets` table (ADR 0002), never returned
  (`PasswordSet` tells whether one is stored). A write without a password keeps it, but
  only while the server URLs and the reader DN stay the same: otherwise it must be typed
  again, so a stored password is never sent to a server it was not entered for (same
  rule for `POST /api/ldap/check`). The CA is PEM text (`TLSConfig.TLSCACert`), added to
  the system roots; skip-verify is off by default.
- Client: `ldap3` with rustls (aws-lc-rs provider, no OpenSSL), in `crane-auth::ldap`.
  URLs `ldap://` or `ldaps://` tried in order; StartTLS for `ldap://`; 10 s timeouts.
- Sign-in: administrators that have a local password always use it (the initial admin
  can never be locked out, even with the directory down); every other account signs in
  against the directory: reader bind → search `(&<filter>(<usernameAttribute>=<value>))`
  → exactly one entry → bind as its DN with the typed password. The value is escaped as
  RFC 4515 requires (every special and non-printable byte as `\XX`) and attribute names
  are validated, so a username cannot widen the search (LDAP injection). Empty passwords
  are rejected before any bind (an empty simple bind is an anonymous bind most servers
  accept). Several matching entries are rejected. Failures keep the rate limiter and are
  recorded in the sign-in log with method `ldap`; an unreachable directory answers 503.
- Accounts are matched by username (case-insensitive). With auto-create off (the
  default) a directory user without a local account is rejected and logged; with it on,
  a password-less standard user is created with no environment access, as for approved
  SSO requests. Other existing accounts sign in through LDAP under the same username
  (switching LDAP on trusts the directory for those names), except accounts bound to a
  single sign-on identity (pinned provider subject): those keep using their provider and
  LDAP refuses them, so a directory entry with the same name cannot take them over.
- Group search (optional): groups under the group base DN whose membership attribute
  holds the user DN (`member`, `uniqueMember`) or the username (`memberUid`) are read by
  `cn`; on every sign-in the user is added to teams with the same name
  (case-insensitive). Memberships are only added, never removed, and leaders keep their
  role. Admin auto-population from groups is not implemented.

## Alternatives

- Delegating auth to an external proxy (oauth2-proxy, Dex): adds a component and does
  not solve the allow-list mapping to our users. Rejected for core; header-based auth
  behind a trusted proxy could be added later.
- Session store in the DB instead of JWT: simpler revocation but breaks
  compatibility with tooling that expects a JWT. JWT + `token_version` covers revocation.
- LDAP/AD: in the reference product; added after the MVP (see the LDAP section). Active
  Directory works as a plain LDAP server (`sAMAccountName`, `member`); no AD preset.

## Consequences

- No user ever appears without an administrator action (or an explicit, audited rule).
- OAuth client secrets are stored encrypted; settings UI never returns them.
