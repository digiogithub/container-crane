# Compatible API coverage

Tracks which endpoints of the reference API (`/api/*`, see
`docs/portainer-feature-analysis.md` §3 and ADR 0008) container-crane implements. Every
implemented row has a test; the "Test" column names it (`crates/crane-server/tests/`).

Legend: ✅ implemented · 🟡 partial (see notes) · ⬜ planned (milestone)

## Authentication and system

| Method | Path | Status | Notes | Test |
|---|---|---|---|---|
| GET | `/api/status` | ✅ | deprecated upstream, kept | `http.rs::status_is_compatible` |
| GET | `/api/system/status` | ✅ | | `http.rs::status_is_compatible` |
| GET | `/api/system/version` | ✅ | `--compat-version` sets the reported version | `http.rs::status_is_compatible` |
| GET | `/api/system/info` | ⬜ M2 | | |
| POST | `/api/auth` | ✅ | `{"jwt"}` + httpOnly cookie; case-insensitive body; rate limited | `http.rs::login_*` |
| POST | `/api/auth/logout` | ✅ | revokes all sessions of the user (token version) | `http.rs::login_me_logout_revokes_token` |
| POST | `/api/auth/oauth/validate` | ⬜ M2 | our SSO uses `/api/auth/oauth/{provider}/login|callback` | |
| GET | `/api/settings/public` | ⬜ M2 | | |
| — | `X-API-Key` header | ✅ | `ccr_` keys; imported `ptr_` digests compatible | `http.rs::api_key_lifecycle` |

## Users, teams

| Method | Path | Status | Notes | Test |
|---|---|---|---|---|
| GET | `/api/users/admin/check` | ✅ | 204 / 404 | `http.rs::admin_init_*` |
| POST | `/api/users/admin/init` | ✅ | `X-Setup-Token`, setup window, password policy | `http.rs::admin_init_*`, `closed_setup_window_refuses_init` |
| GET | `/api/users/me` | ✅ | | `http.rs::login_me_logout_revokes_token` |
| POST | `/api/users` | ✅ | admin only; empty password = SSO-only user | `docker_proxy.rs::rbac_limits_standard_users` |
| GET/PUT/DELETE | `/api/users`, `/api/users/{id}` | ⬜ M2 | | |
| PUT | `/api/users/{id}/passwd` | ⬜ M2 | | |
| GET/POST | `/api/users/{id}/tokens` | ✅ | create only for oneself, not with an API key, password re-check | `http.rs::api_key_lifecycle` |
| DELETE | `/api/users/{id}/tokens/{keyID}` | ✅ | | `http.rs::api_key_lifecycle` |
| * | `/api/teams`, `/api/team_memberships` | ⬜ M2 | native `/api/crane/teams` exists | |

## Environments

| Method | Path | Status | Notes | Test |
|---|---|---|---|---|
| GET | `/api/endpoints` | 🟡 | filtered by access; no paging/filters yet; access policies empty | `docker_proxy.rs::*` |
| GET | `/api/endpoints/{id}` | ✅ | | `docker_proxy.rs::snapshots_feed_compatible_status` |
| POST | `/api/endpoints` (multipart) | ⬜ M2 | native `/api/crane/environments` exists | |
| PUT/DELETE | `/api/endpoints/{id}` | ⬜ M2 | | |
| POST | `/api/endpoints/snapshot`, `/api/endpoints/{id}/snapshot` | ✅ | Docker + Kubernetes summaries | `docker_proxy.rs::snapshots_feed_compatible_status` |
| ANY | `/api/endpoints/{id}/docker/*` | 🟡 | streaming, RBAC per call; no resource-control filtering, no hijacked attach | `docker_proxy.rs::*` |
| ANY | `/api/endpoints/{id}/kubernetes/*` | 🟡 | kubeconfig + in-cluster; RBAC per call; namespace access lists pending | `docker_proxy.rs::kubernetes_proxy_with_kubeconfig_and_rbac` |
| * | `/api/endpoint_groups`, `/api/tags` | ⬜ M2 | | |

## Stacks, registries, settings, templates, websockets

All ⬜ (M2 for tier 1, M3 for tier 2); see the roadmap.
