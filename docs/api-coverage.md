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
| GET | `/api/system/info` | ✅ | Platform from the runtime; agent counts from environments | `http.rs::public_settings_and_system_info` |
| GET | `/api/system/nodes` | ✅ | `{nodes}`: sum of the last snapshots' node counts (swarm nodes, Kubernetes nodes; 1 for a standalone engine or an environment never snapshotted) | `http.rs::public_settings_and_system_info` |
| GET | `/api/motd` | ✅ | always empty (`Message: ""`): the reference fetches it from its vendor, this server contacts no one | `http.rs::public_settings_and_system_info` |
| POST | `/api/system/upgrade` | ⛔ | upgrades the reference to its commercial edition; nothing to upgrade to | |
| POST | `/api/auth` | ✅ | `{"jwt"}` + httpOnly cookie; case-insensitive body; rate limited; with `AuthenticationMethod` 2 every account except administrators that have a local password signs in against LDAP (search with the reader, bind as the user; empty passwords refused; 503 when the directory is unreachable) | `http.rs::login_*`, `ldap.rs::local_admin_still_signs_in_when_the_directory_is_down`, `ldap.rs::real_directory` (ignored, `CRANE_TEST_LDAP`) |
| POST | `/api/auth/logout` | ✅ | revokes all sessions of the user (token version) | `http.rs::login_me_logout_revokes_token` |
| POST | `/api/auth/oauth/validate` | ⛔ | by design: it trades a bare code for a session with one implicit provider, without state or PKCE; our SSO (several providers, state + PKCE checked) runs through `/api/auth/oauth/{provider}/login|callback` | |
| POST | `/api/resource_controls` | 🟡 | administrators; types 1-7 (container, service, volume, network, secret, stack `{env}_{name}`, config); 409 when one exists | `docker_proxy.rs::standard_users_only_reach_their_own_resources`, `git_stacks.rs` |
| PUT/DELETE | `/api/resource_controls/{id}` | 🟡 | PUT by administrators or a listed owner (owners cannot restrict to administrators or drop themselves); DELETE administrators | `docker_proxy.rs::standard_users_only_reach_their_own_resources` |
| POST | `/api/backup` | 🟡 | administrators; `{"password"}` → tar.gz (sealed when a password is given); own format (ADR 0013) | `backup.rs::backup_restores_on_a_fresh_instance_with_another_key` |
| POST | `/api/restore` | 🟡 | multipart `file`, `password`; fresh instance only (setup token, window); secrets re-encrypted to this instance key; restarts the server | `backup.rs::backup_restores_on_a_fresh_instance_with_another_key` |
| GET/PUT/POST | `/api/backup/s3/settings` | 🟡 | administrators; reference field names (`accessKeyID`, `secretAccessKey`, `region`, `bucketName`, `s3CompatibleHost`, `password`, `cronRule`) plus `enabled`, `prefix`, `pathStyle`, `keepLast`; secrets never returned (`secretAccessKeySet`, `passwordSet`), an empty secret keeps the stored one; https only (http on loopback); ADR 0013 | `backup_s3.rs::s3_backups_upload_prune_and_restore` |
| POST | `/api/backup/s3/execute` | 🟡 | administrators; backs up now with the stored settings (a body is ignored); 409 while one runs, 502 when S3 refuses | `backup_s3.rs::s3_backups_upload_prune_and_restore` |
| GET | `/api/backup/s3/status` | 🟡 | administrators; `Failed`, `TimestampUTC` plus `time`, `ok`, `size`, `key`, `error`, `trigger`, `pruned`, `running` | `backup_s3.rs::s3_backups_upload_prune_and_restore` |
| GET | `/api/backup/s3/backups` | ✅ | ours: our archives under the prefix, newest first | `backup_s3.rs::s3_backups_upload_prune_and_restore` |
| POST | `/api/backup/s3/restore` | 🟡 | `{"key", "password", ...connection fields}`; fresh instance (setup token, window) with the connection in the body, or an administrator with the stored settings (replaces all data); restarts the server | `backup_s3.rs::s3_backups_upload_prune_and_restore`, `real_s3` (ignored, `CRANE_TEST_S3`) |
| GET | `/api/templates` | 🟡 | document from `--templates` / `TemplatesURL` (empty by default: no app templates), cached 5 min; `administrator_only` hidden from others; ids by position when missing | `templates.rs::app_and_custom_templates` |
| POST | `/api/templates/{id}/file` | 🟡 | Git-based templates (`repository.url` + `stackfile`) | `templates.rs::app_and_custom_templates` |
| GET | `/api/custom_templates` | 🟡 | `?type=` (repeatable); `edge=true` → empty (no Edge); visibility by resource control type 8 | `templates.rs::app_and_custom_templates` |
| POST | `/api/custom_templates/create/{string,file,repository}` | 🟡 | administrators' templates public, others private to their author; repository over http(s) only | `templates.rs::app_and_custom_templates` |
| GET/PUT/DELETE | `/api/custom_templates/{id}` | 🟡 | changes by the author or administrators | `templates.rs::app_and_custom_templates` |
| GET | `/api/custom_templates/{id}/file` | 🟡 | | `templates.rs::app_and_custom_templates` |
| PUT | `/api/custom_templates/{id}/git_fetch` | 🟡 | returns `{"FileContent"}` | `templates.rs::app_and_custom_templates` |
| GET/POST | `/api/users/{id}/helm/repositories` | 🟡 | self or administrators; `{"GlobalRepository","UserRepositories"}`; POST checks `index.yaml` | `helm.rs::repositories_and_chart_browsing` |
| DELETE | `/api/users/{id}/helm/repositories/{repo}` | 🟡 | | `helm.rs::repositories_and_chart_browsing` |
| GET | `/api/templates/helm?repo=` | 🟡 | index as JSON; global or own repositories only | `helm.rs::repositories_and_chart_browsing` |
| GET | `/api/templates/helm/{values,readme,chart}` | 🟡 | `helm show`, text | `helm.rs::repositories_and_chart_browsing` |
| GET/POST | `/api/endpoints/{id}/kubernetes/helm` | 🟡 | list (`namespace`, `filter`, `selector`); install/upgrade `{Name,Repo,Chart,Namespace,Values,Version,Atomic}`, `?dryRun=`; runs with the user's own Kubernetes rights (ADR 0012) | `helm.rs::releases_with_the_users_rights` (k3s) |
| GET/DELETE | `/api/endpoints/{id}/kubernetes/helm/{release}` | 🟡 | status + `values` + `manifest` (`revision`); uninstall | `helm.rs::releases_with_the_users_rights` (k3s) |
| GET | `/api/endpoints/{id}/kubernetes/helm/{release}/history` | 🟡 | | `helm.rs::releases_with_the_users_rights` (k3s) |
| POST | `/api/endpoints/{id}/kubernetes/helm/{release}/rollback` | 🟡 | `revision` optional (previous) | `helm.rs::releases_with_the_users_rights` (k3s) |
| GET/PUT | `/api/ssl` | ✅ | administrators; PEM `cert`+`key` checked to match, stored under `<data>/certs/` and hot-reloaded into the HTTPS listener (409 when set by `--tls-cert`); `httpEnabled` applies on the next start (refused when HTTPS is off) | `ssl.rs::ssl_settings_store_an_uploaded_certificate` |
| GET/PUT | `/api/settings` | 🟡 | administrators; `LogoURL`, `SnapshotInterval` (applied at runtime, ≥ 1m or `0s`), `UserSessionTimeout` (new sessions, 1m..720h), `TemplatesURL`, `HelmRepositoryURL`; `AuthenticationMethod` 1/2 (3 refused: OAuth/OIDC SSO lives on our own endpoints, ADR 0006) and `LDAPSettings` (`URLs`/`URL`, `StartTLS`, `TLSConfig.TLS`/`TLSSkipVerify`, `TLSConfig.TLSCACert` as PEM text instead of a file path, `AnonymousMode`, `ReaderDN`, write-only `Password`, `SearchSettings`, `GroupSearchSettings`, `AutoCreateUsers`; `PasswordSet` added; admin auto-populate not implemented); telemetry always off; other fields read-only or ignored | `http.rs::settings_read_update_and_apply`, `ldap.rs::settings_are_admin_only_validated_and_never_return_the_password` |
| GET | `/api/settings/public` | 🟡 | `AuthenticationMethod` 1 or 2 (LDAP); our SSO buttons come from `/api/crane/auth/providers` | `http.rs::public_settings_and_system_info`, `ldap.rs::settings_are_admin_only_validated_and_never_return_the_password` |
| POST | `/api/ldap/check` | ✅ | administrators; `{"LDAPSettings"}` merged over the stored settings (stored password reused only for the same servers and reader DN), binds with the reader account; 204 or 400 with the reason | `ldap.rs::local_admin_still_signs_in_when_the_directory_is_down`, `ldap.rs::real_directory` (ignored) |
| — | `X-API-Key` header | ✅ | `ccr_` keys; imported `ptr_` digests compatible | `http.rs::api_key_lifecycle` |

## Users, teams

| Method | Path | Status | Notes | Test |
|---|---|---|---|---|
| GET | `/api/users/admin/check` | ✅ | 204 / 404 | `http.rs::admin_init_*` |
| POST | `/api/users/admin/init` | ✅ | `X-Setup-Token`, setup window, password policy | `http.rs::admin_init_*`, `closed_setup_window_refuses_init` |
| GET | `/api/users/me` | ✅ | | `http.rs::login_me_logout_revokes_token` |
| GET | `/api/users/{id}/effective-access` | 🟡 | administrators or the user; per environment: applying role bindings (source user/team, scope environment/group), permissions, ownership/namespace restriction (own shape: the reference's is unverified) | `docker_proxy.rs::effective_access_and_environment_summary` |
| GET/PUT | `/api/users/{id}` | ✅ | self or admin; admins rename, change role (revokes sessions), reset passwords; last admin cannot be demoted | `http.rs::user_updates_and_password_changes` |
| PUT | `/api/users/{id}/passwd` | ✅ | own account, current password required, sessions revoked | `http.rs::user_updates_and_password_changes` |
| POST | `/api/users` | ✅ | admin only; empty password = SSO-only user | `docker_proxy.rs::rbac_limits_standard_users` |
| GET | `/api/users` | ✅ | non-admins see only themselves | `http.rs::users_list_and_last_admin_protection` |
| DELETE | `/api/users/{id}` | ✅ | 409 for the last administrator | `http.rs::users_list_and_last_admin_protection` |
| GET/POST | `/api/users/{id}/tokens` | ✅ | create only for oneself, not with an API key, password re-check | `http.rs::api_key_lifecycle` |
| DELETE | `/api/users/{id}/tokens/{keyID}` | ✅ | | `http.rs::api_key_lifecycle` |
| GET/POST | `/api/teams` | ✅ | non-admins see their own teams; `TeamLeaders` on create | `docker_proxy.rs::teams_and_leader_managed_memberships` |
| GET/PUT/DELETE | `/api/teams/{id}` | ✅ | delete also removes the team's role bindings and namespace grants | `docker_proxy.rs::teams_and_leader_managed_memberships` |
| GET | `/api/teams/{id}/memberships`, `/api/users/{id}/memberships` | ✅ | | `docker_proxy.rs::teams_and_leader_managed_memberships` |
| GET/POST | `/api/team_memberships` | ✅ | leaders add members (not leaders); 409 duplicate | `docker_proxy.rs::teams_and_leader_managed_memberships` |
| PUT/DELETE | `/api/team_memberships/{id}` | ✅ | role change admin-only; leaders remove members | `docker_proxy.rs::teams_and_leader_managed_memberships` |

## Environments

| Method | Path | Status | Notes | Test |
|---|---|---|---|---|
| GET | `/api/endpoints` | 🟡 | filtered by access; `start`/`limit`, `search`, `types`, `groupIds`, `tagIds` (+`tagsPartialMatch`), `endpointIds`, `excludeIds`; `X-Total-Count`/`X-Total-Available`; `User/TeamAccessPolicies` from role bindings (admins only) | `docker_proxy.rs::*` |
| GET | `/api/endpoints/{id}` | ✅ | edge environments: `EdgeID` for administrators only (empty otherwise), `EdgeKey`, `Heartbeat`, `LastCheckInDate` | `docker_proxy.rs::snapshots_feed_compatible_status`, `src/tunnel/e2e.rs::edge_environment_through_the_tunnel` |
| POST | `/api/endpoints` (multipart) | 🟡 | `EndpointCreationType` 1 (socket or tcp, TLS file parts), 2 (agent: Docker or Kubernetes, from the platform its `/ping` reports; certificate pinned), 4 (edge agent: `URL` = server URL for agents, `EdgeTunnelServerAddress`, `EdgeCheckinInterval`, optional `EdgeID` (a UUID; default random); answers with `EdgeKey` and `EdgeID`), 5; Azure refused | `docker_proxy.rs::compatible_endpoint_create_and_delete`, `agent.rs::kubernetes_agent_is_detected_and_proxied`, `src/tunnel/e2e.rs::edge_environment_through_the_tunnel` |
| PUT | `/api/endpoints/{id}` | 🟡 | Name, URL (Docker), PublicURL, GroupID, TagIDs, `UserAccessPolicies`/`TeamAccessPolicies` (replace the environment's bindings; `RoleId` 0 = Standard user), `TLS`/`TLSSkipVerify`/`TLSSkipClientVerify` with files from `/api/upload/tls`; kubeconfig via the native API | `docker_proxy.rs::groups_tags_and_endpoint_updates`, `endpoint_update_sets_access_policies_and_tls` |
| POST | `/api/upload/tls/{ca,cert,key}?folder=<environment id>` | ✅ | admin; multipart `file` (PEM); consumed by the next `PUT /api/endpoints/{id}` with `TLS: true` | `docker_proxy.rs::endpoint_update_sets_access_policies_and_tls` |
| DELETE | `/api/endpoints/{id}` | ✅ | stored secrets removed too | `docker_proxy.rs::compatible_endpoint_create_and_delete` |
| PUT | `/api/endpoints/{id}/settings` | 🟡 | `SecuritySettings` enforced for regular users (Docker proxy bodies and compose stacks); `EnableGPUManagement`/`Gpus` stored only | `docker_proxy.rs::security_settings_restrict_regular_users` |
| POST | `/api/endpoints/snapshot`, `/api/endpoints/{id}/snapshot` | ✅ | Docker + Kubernetes summaries | `docker_proxy.rs::snapshots_feed_compatible_status` |
| GET | `/api/endpoints/summary` | 🟡 | `{Total, Up, Down, Docker, Kubernetes, Types, Groups}` over the environments the caller sees (own shape) | `docker_proxy.rs::effective_access_and_environment_summary` |
| PUT | `/api/endpoints/relations` | ✅ | administrators; `{Relations: {"<id>": {Group, Tags, EdgeGroups}}}` as in the reference API docs (CE 2.45.5); fields left out are kept; tags replace the list; every environment, group and tag is checked first (404, nothing applied); non-empty `EdgeGroups` 400 (no edge groups) | `docker_proxy.rs::endpoint_relations_update_groups_and_tags_atomically` |
| GET | `/api/endpoints/{id}/edge/status` | ✅ | edge agent poll (unauthenticated; `X-PortainerAgent-EdgeID` must equal the edge ID fixed at creation; every failure, including unknown or non-edge environments, is the same 403 `Invalid Edge identifier`). Records the check-in (heartbeat = last poll within two intervals plus 20 s), agent version and platform (`Portainer-Agent-Platform` 2 turns the environment into a Kubernetes edge one). Answers `{status IDLE/REQUIRED/ACTIVE, port, checkin, credentials, schedules: [], stacks: {}, edge_configurations: {}}` with an `ETag`; `If-None-Match` (comma-separated list) → 304. Tunnel credentials only with `REQUIRED`: single-use, expiring after two check-ins plus 30 s (ADR 0010) | `src/tunnel/e2e.rs::edge_environment_through_the_tunnel`, `edge_agent.rs::real_edge_agent` (ignored, agent container) |
| GET | `/api/endpoints/{id}/edge/stacks/{stackId}` | 🟡 | edge ID checked, then 404: no edge stacks yet (we never announce any) | `src/tunnel/e2e.rs::edge_environment_through_the_tunnel` |
| POST | `/api/endpoints/{id}/edge/jobs/{jobId}/logs` | 🟡 | edge ID checked, then 404: no edge jobs yet (we never schedule any) | |
| PUT | `/api/edge_stacks/{id}/status`, GET `/api/edge_configurations/{id}/files`, PUT `/api/edge_configurations/{id}/{state}` | 🟡 | 404: no edge stacks or configurations exist (the agent only calls them for items we announced) | |
| PUT | `/api/endpoints/{id}/association` | ✅ | administrators; edge environments (else 400); rotates the edge ID (the reference frees the environment for the next poller instead, ADR 0010), drops the association, agent version and tunnel; 204 | `src/tunnel/e2e.rs::deassociation_rotates_the_edge_id` |
| POST | `/api/endpoints/global-key` | 🟡 | 400: automatic onboarding with a global key is not supported | `src/tunnel/e2e.rs::edge_environment_through_the_tunnel` |
| POST | `/api/endpoints/edge/async` | ✅ | async edge agents (not in the CE spec, ADR 0010): gzip snapshots (full, then RFC 6902 patches checked by FNV-1a hash; `needFullSnapshot` otherwise), queued container/image/volume commands acknowledged by `commandTimestamp`; the environment's Docker API is served from the snapshot (reads) and queues commands (202), 501 otherwise; `Edge.AsyncMode` and the `edgeAsync` list filter | `src/api/edge_async.rs::async_agent_snapshots_and_commands`, `tests/edge_agent.rs::real_async_edge_agent` (ignored, real agent) |
| — | tunnel listener (`--tunnel-addr`, default `0.0.0.0:8000`) | ✅ | chisel-compatible reverse tunnel (SSH over websocket, subprotocol `chisel-v3`), native Rust; `GET /health`; one tunnel per environment; connection caps (256, 8 per address or IPv6 /64 until the tunnel is open) and handshake timeouts (upgrade, then SSH); see ADR 0010 | `src/tunnel/e2e.rs::edge_environment_through_the_tunnel`, `edge_agent.rs::real_edge_agent` (ignored) |
| GET/POST | `/api/webhooks` | ✅ | service webhooks (`WebhookType` 1); `filters={ResourceID,EndpointID}`; list limited to reachable environments | `docker_proxy.rs::service_webhooks_and_force_update` |
| PUT/DELETE | `/api/webhooks/{id}` | ✅ | PUT changes `RegistryID` | `docker_proxy.rs::service_webhooks_and_force_update` |
| POST | `/api/webhooks/{token}?tag=` | ✅ | unauthenticated; force update with image pull (optionally a new tag) | `docker_proxy.rs::service_webhooks_and_force_update` |
| PUT | `/api/endpoints/{id}/forceupdateservice` | ✅ | `{serviceID, pullImage}` | `docker_proxy.rs::service_webhooks_and_force_update` |
| GET | `/api/endpoints/{id}/registries` | ✅ | registries the caller may use on the environment | `docker_proxy.rs::registry_access_per_environment` |
| PUT | `/api/endpoints/{id}/registries/{registryId}` | ✅ | `UserAccessPolicies`/`TeamAccessPolicies`/`Namespaces` (namespaces stored only); empty = administrators only; `Unrestricted: true` (ours) lifts it; enforced on pulls, builds, recreate, service updates and compose stacks; `RegistryAccesses` shown on `/api/registries` to administrators | `docker_proxy.rs::registry_access_per_environment` |
| GET | `/api/endpoints/{id}/dockerhub/{registryId}` | ✅ | `{limit, remaining}` from Docker Hub's rate-limit headers (probe manifest, HEAD: not counted); `0` = anonymous, otherwise a Docker Hub registry usable on the environment (404 if not, 400 if not Docker Hub); asked from this server, also for agent/edge environments; both 0 when Docker Hub sends no limit | `registry_browse.rs::docker_hub_pull_limits` |
| GET | `/api/roles` | ✅ | built-in roles; `Authorizations` uses our permission names | `docker_proxy.rs::roles_batch_delete_and_stack_by_name` |
| POST / DELETE | `/api/endpoints/delete`, `/api/endpoints` | ✅ | batch `{"endpoints":[{"id"}]}`, admin | `docker_proxy.rs::roles_batch_delete_and_stack_by_name` |
| DELETE | `/api/stacks/name/{name}?endpointId=` | ✅ | | `docker_proxy.rs::roles_batch_delete_and_stack_by_name` |
| GET | `/api/docker/{id}/dashboard` | ✅ | container/image/volume/network/service/stack counts, ownership-filtered | `docker_proxy.rs::docker_dashboard_and_recreate` |
| GET | `/api/docker/{id}/images` | ✅ | engine image list; `withUsage=true` adds `Used` (a container uses the image) | `docker_proxy.rs::docker_dashboard_and_recreate` |
| POST | `/api/docker/{id}/containers/{containerId}/recreate` | ✅ | `PullImage`; same config and networks, old container restored on failure, ownership follows | `docker_proxy.rs::docker_dashboard_and_recreate` |
| GET | `/api/docker/{id}/containers/{containerId}/gpus` | ✅ | `{gpus}` from `HostConfig.DeviceRequests` (GPU capability or nvidia driver): `all`, device ids comma separated, a count, or empty; container ownership checked | `docker_proxy.rs::docker_dashboard_and_recreate` |
| ANY | `/api/endpoints/{id}/docker/*` | 🟡 | streaming, RBAC per call; resource ownership for Standard users (lists filtered, per-resource checks, creations owned; ADR 0007); hijacked calls (`Upgrade: tcp`/`h2c`: attach, exec start) passed through, so the Docker CLI works with `DOCKER_HOST=tcp://<host>/api/endpoints/<id>/docker` and credentials in `config.json` `HttpHeaders`; BuildKit builds do not (buildx does not send those headers on its session), the classic builder does | `stacks.rs::docker_cli_attach_and_exec_through_the_proxy` (ignored, local Docker), `docker_proxy.rs::*` |
| ANY | `/api/endpoints/{id}/docker/[v2/]browse/*` (incl. `POST browse/put`) | ✅ | passed to the agent's file API with the reference's rules: with `volumeID`, environment managers, or regular users when `allowVolumeBrowserForRegularUsers` is on and (under ownership) the volume is theirs; without it (host filesystem), environment managers only and only with `enableHostManagementFeatures` | `docker_proxy.rs::security_settings_restrict_regular_users` |
| ANY | `/api/endpoints/{id}/kubernetes/*` | 🟡 | kubeconfig + in-cluster + standard agent; RBAC per call; standard users limited to granted namespaces + `default` (lists filtered; watches only inside a granted namespace, cluster-wide watches refused for any `watch` value the API server reads as true) | `docker_proxy.rs::kubernetes_*` |
| — | Docker environments through a standard agent | 🟡 | ECDSA P-256 signature (`AGENT_SECRET` supported), agent certificate pinned on creation/first contact; proxy, snapshots, exec, compose and Swarm stacks (the CLI goes through a per-operation local unix-socket relay that signs and pins; Swarm verified with the agent as a global service, `agent.rs::swarm_stack_through_the_agent`); on a multi-node Swarm, calls on one container or exec without `X-PortainerAgent-Target` get it added by the server (node from the `Portainer.Agent.NodeName` annotation of a filtered list, or by asking each node for an exec; cached 2 min), a client-given target passes unchanged (`agent.rs::containers_on_another_node_are_reached`) | `agent.rs::*` (contract test against a real agent: `real_agent_accepts_our_signature`, ignored) |
| — | Kubernetes environments through a standard agent | 🟡 | Type 6; requests go to `<agent>/kubernetes/*` signed and over the pinned TLS, the agent uses its own service account; Kubernetes proxy, compatible helpers, snapshots, manifest stacks, pod exec (via the Kubernetes exec upgrade), kubectl shell (same path; not run against a real agent: its image is not available offline), MCP tools; **no Helm** (the `helm` CLI needs direct API access) | `agent.rs::kubernetes_agent_is_detected_and_proxied`, `kube_agent.rs::kubernetes_through_a_real_agent` (ignored, real agent on k3s) |
| GET (ws) | `/api/websocket/kubernetes-shell?endpointId=` | ✅ | kubectl shell in a per-user pod with RBAC generated from the user's access (ADR 0007) | `kubectl_shell.rs::kubectl_shell_has_the_users_rights_only` (ignored, k3s) |
| GET | `/api/kubernetes/config?ids[]=` | ✅ | kubeconfig pointing at our Kubernetes proxy with the caller's own credential (JWT or API key; API keys also accepted as bearer); HTTPS only, since kubectl drops tokens over HTTP | `kubeconfig.rs::kubectl_through_the_proxy_with_user_rights` (ignored, real kubectl + k3s) |
| GET | `/api/kubernetes/{id}/version` | ✅ | cluster version info plus `supportsPodRestart: false` | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| POST | `/api/kubernetes/{id}/namespaces/{ns}/pods/{name}/restart` | ⛔ | needs the Kubernetes 1.35 alpha pod-restart subresource; `version` reports `supportsPodRestart: false`, and the forms restart through the deployment annotation (`PATCH` above) | |
| GET | `/api/kubernetes/{id}/rbac_enabled` | ✅ | true when `rbac.authorization.k8s.io` is served | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/dashboard` | ✅ | counts in the namespaces the caller sees; applications = Deployments + StatefulSets + DaemonSets | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET/POST/PUT/DELETE | `/api/kubernetes/{id}/namespaces` | ✅ | list (`withResourceQuota`, `withUnhealthyEvents`; restricted users see granted + `default`); create `{Name,Owner,Annotations,ResourceQuota{enabled,cpu,memory}}` (quota `crane-rq-<ns>` sets requests and limits); PUT = deprecated update (name in body); DELETE body = list of names, system namespaces and `default` refused, namespace access lists cleared | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET/PUT | `/api/kubernetes/{id}/namespaces/{ns}` | ✅ | details (`withResourceQuota`); update annotations/owner/quota (`enabled: false` removes it) | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/namespaces/count` | ✅ |  | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| PUT | `/api/kubernetes/{id}/namespaces/{ns}/system` | ✅ | `{System}`; stored in the environment configuration (`kube-system`, `kube-public`, `kube-node-lease` are system by default) | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/namespaces/{ns}/resource_quotas` | ✅ | ResourceQuotaList | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/configmaps[/count]`, `/namespaces/{ns}/configmaps` | ✅ | `isUsed` fills `IsUsed`/`ConfigurationOwner(s)` from pod references (ReplicaSet pods reported as their Deployment) | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| POST/GET/PUT/DELETE | `/api/kubernetes/{id}/namespaces/{ns}/configmaps[/{name}]` | ✅ | PUT: a missing field keeps the live value | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/secrets[/count]`, `/namespaces/{ns}/secrets` | ✅ | `Data` only for callers with `secret.read`; values as text | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| POST/GET/PUT/DELETE | `/api/kubernetes/{id}/namespaces/{ns}/secrets[/{name}]` | ✅ | type immutable; PUT returns metadata only | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/services[/count]` | ✅ | `withApplications` | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET/POST/PUT | `/api/kubernetes/{id}/namespaces/{ns}/services` | ✅ | PUT takes the name in the body; cluster IPs kept | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| POST | `/api/kubernetes/{id}/services/delete`, `/ingresses/delete` | ✅ | `{"<ns>": ["name"]}`; missing objects ignored | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/ingresses[/count]` | ✅ | `withServices` fills `HasService`; `Type` = controller of the class | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET/POST/PUT | `/api/kubernetes/{id}/namespaces/{ns}/ingresses[/{name}]` | ✅ | one rule per host; hosts without paths kept as bare rules | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/ingressclasses` | ✅ | readable by restricted users, as through the proxy | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/applications[/count]` | 🟡 | `namespace`, `nodeName`; checked against the reference API docs (CE 2.45.5): `Pods` (Name, Uid, NodeName, Status, PodIP, ContainerName, Image, ImagePullPolicy, Resource, CreationDate, plus RestartCount), `PublishedPorts` (the selecting Service's ports with `IngressRules` {Host, IP, Path, TLS [{hosts}]} of ingresses routing to that port by number or name, plus TargetPort/NodePort/Protocol), `Resource` (requests/limits of the running pods; CPU in cores), `Configurations` (Kind, Name of the ConfigMaps/Secrets from env, envFrom, volumes; the reference's `ConfigurationOwner` and `Data` are not filled: the docs do not say where the owner comes from, and secret data does not belong in a listing); `withDependencies` ignored (always filled) | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/pods`, `/namespaces/{ns}/pods` | ✅ | PodList; `labelSelector`, `fieldSelector` | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| DELETE | `/api/kubernetes/{id}/namespaces/{ns}/pods/{name}` | ✅ |  | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/nodes` | ✅ | Node objects | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| POST | `/api/kubernetes/{id}/nodes/{name}/drain` | ✅ | `environment.manage`; `kubectl drain` options `IgnoreDaemonSets`, `DeleteEmptyDirData`, `Force`, `DisableEviction`, `GracePeriodSeconds` (negative = pod default), `TimeoutSeconds` (retries evictions refused by a PodDisruptionBudget until then); a missing option keeps the lenient default (DaemonSet pods skipped, emptyDir and unmanaged pods evicted); pods the options forbid removing → 409 before cordoning; refused evictions → 409 | `kube_compat.rs::kubernetes_helpers` (ignored, k3s), `crane-kube nodes::tests` |
| GET | `/api/kubernetes/{id}/events`, `/namespaces/{ns}/events` | ✅ | `resourceId` (involved object UID) | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/volumes[/count]`, `/volumes/{ns}/{name}`, `/namespaces/{ns}/volumes` | 🟡 | map keyed `namespace/name` (reference key format unverified); PVC + bound PV + storage class; `withApplications` | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/clusterroles`, `/clusterrolebindings` | ✅ | environment managers only (refused to namespace-restricted users) | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/roles`, `/rolebindings`, `/serviceaccounts` | ✅ | filtered by namespace | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| POST | `/api/kubernetes/{id}/cluster_roles/delete`, `/cluster_role_bindings/delete`, `/roles/delete`, `/role_bindings/delete`, `/service_accounts/delete` | ✅ | need `environment.manage` (403 to namespace-granted standard users); invalid names 400 before any delete; missing names ignored | `kube_compat.rs::rbac_objects_are_deleted` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/deployments`, `/namespaces/{ns}/deployments[/{name}]`, `/namespaces/{ns}/replicasets` | ✅ | Kubernetes objects (camelCase), filtered by namespace access | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| PUT | `/api/kubernetes/{id}/namespaces/{ns}/deployments/{name}/scale` | ✅ | `{replicas}`; needs `operate` | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| POST | `/api/kubernetes/{id}/namespaces/{ns}/deployments/{name}/rollback` | ✅ | `{revision}` (the reference's body) or `?revision=`; 0 or none: the previous revision, as `kubectl rollout undo` (previous revision by default); replaces the template, 409 on a concurrent change | `kube_compat.rs::kubernetes_helpers`, `deployment_and_claim_writes` (ignored, k3s) |
| POST | `/api/kubernetes/{id}/namespaces/{ns}/deployments` | ✅ | `K8sDeploymentWriteRequest` (name, labels, annotations, replicas, selector, pod: labels, annotations, claim volumes, containers with image, pull policy, command/args, workingDir, env (values or `secretRef`), `envFromSecrets`, ports, resources, mounts) → 200 with the deployment; selector defaults to the pod labels or `app: <name>`; needs `resource.create`; 409 if it exists | `kube_compat.rs::deployment_and_claim_writes` (ignored, k3s) |
| PUT | `/api/kubernetes/{id}/namespaces/{ns}/deployments/{name}` | ✅ | same body merged onto the live deployment: fields left out and fields the model lacks (strategy, probes, other volumes, config map `envFrom`) are kept; containers are matched by name; the selector is ignored and its labels stay on the pods; re-merged on a resource-version race, 409 after three | `kube_compat.rs::deployment_and_claim_writes` (ignored, k3s) |
| PATCH | `/api/kubernetes/{id}/namespaces/{ns}/deployments/{name}` | ✅ | `{annotations, podAnnotations}` merged; a pod annotation rolls the pods; keys validated; needs `operate` | `kube_compat.rs::deployment_and_claim_writes` (ignored, k3s) |
| DELETE | `/api/kubernetes/{id}/namespaces/{ns}/deployments/{name}` | ✅ | needs `delete` | unit only |
| GET | `/api/kubernetes/{id}/namespaces/{ns}/pods/{name}/log` | ✅ | plain text; `container`, `tailLines` (default 1000), `sinceSeconds`, `previous`, `timestamps`; needs `logs` | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET/POST | `/api/kubernetes/{id}/jobs[/delete]`, `/cron_jobs[/delete]` | ✅ | arrays of `K8sJob` / `K8sCronJob` (each cron job with its `Jobs`); `namespace` filter; jobs of cron jobs only with `includeCronJobChildren=true`; `Status` is `Running`/`Succeeded`/`Failed`/`Pending`; deletes propagate in background (pods go too) | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET/POST | `/api/kubernetes/{id}/persistent_volume_claims[/delete]`, `/namespaces/{ns}/persistent_volume_claims[/{name}]` | ✅ | lists and the single GET return `K8sPersistentVolumeClaim` (`humanReadableAccessModes`, `owningApplications`, `storageClass`, ...) | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| POST | `/api/kubernetes/{id}/namespaces/{ns}/persistent_volume_claims` | ✅ | `{name, storage, accessModes, storageClass, volumeMode, labels, annotations}` → 200 `K8sPersistentVolumeClaim`; `ReadWriteOnce` and the cluster default class unless given; needs `resource.create` | `kube_compat.rs::deployment_and_claim_writes` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/persistent_volumes[/{name}]`, `/storage_classes[/{name}]` | ✅ | arrays of `K8sPersistentVolume` / `K8sStorageClass` (plus `volumeBindingMode`); PVs: environment managers only | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/nodes_limits`, `/max_resource_limits` | ✅ | free CPU (millicores) / memory (bytes) = allocatable minus pod requests | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/metrics/nodes[/{name}]`, `/metrics/pods/namespace/{ns}`, `/metrics/pods/{ns}/{name}` | ✅ | metrics-server data; 404 when it is not installed | `kube_compat.rs::kubernetes_helpers` (ignored, k3s) (404 path) |
| GET | `/api/kubernetes/{id}/metrics/applications_resources` | ✅ | `node` filter; `{CpuRequest, CpuLimit, MemoryRequest, MemoryLimit}` summed over non-terminated pods the caller sees; CPU in cores (number), memory in bytes, as in the reference API docs (CE 2.45.5) | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| GET/PUT | `/api/kubernetes/{id}/ingresscontrollers` | ✅ | `[{Name (controller), ClassName, Type (nginx/traefik/other/custom), Availability, New, Used, Blocked, BlockedNamespaces}]`, `allowedOnly`; PUT list of `{ClassName, Availability}` (`environment.manage`), stored in the environment configuration; new classes are allowed; non-managers cannot create/update ingresses with a blocked class (403) | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| GET/PUT | `/api/kubernetes/{id}/namespaces/{ns}/ingresscontrollers` | ✅ | `Availability` per namespace (global block or namespace block); PUT adds/removes the namespace from each class's blocked list (`k8s.namespace.manage`) | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| GET/PUT | `/api/kubernetes/{id}/resource_overcommit` | ✅ | own endpoint (the reference keeps `EnableResourceOverCommit`/`ResourceOverCommitPercentage` in the environment settings): `{enabled, reservePercent, capacity, assigned}` (CPU millicores, memory bytes); PUT `{enabled, reservePercent 0..90}` (`environment.manage`); when off, namespace create/update refuses (400) a quota that does not fit allocatable capacity minus the reserve minus other namespaces' quotas | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/describe?kind=&name=&namespace=` | 🟡 | `{"describe": text}` built in process (no kubectl): Pod, Deployment, StatefulSet, DaemonSet, Service, Ingress, ConfigMap, Secret (sizes only), PVC, PV, Node, Namespace, Job, CronJob with conditions and events; layout close to, not identical with, kubectl | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| POST | `/api/kubernetes/{id}/manifests/dry_run` | ✅ | `{manifests: [yaml], namespace}` as in the reference API docs (CE 2.45.5), or one `manifest` (also `StackFileContent`); server-side apply with `dryRun=All` per object → `{valid, results: [{documentIndex, kind, name, namespace, status: pass/fail, message, apiVersion, valid, error}]}`; `documentIndex` counts non-empty documents across manifests; a malformed document is a failed result of its own; a namespaced object declaring another namespace than the requested one fails; 400 when there is no document; needs `resource.create` | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| PUT | `/api/kubernetes/{id}/namespaces/{ns}/persistent_volume_claims/{name}/resize` | ✅ | `{size}`; grow only, storage class must allow expansion (400 otherwise); needs `resource.create` | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| POST | `/api/kubernetes/{id}/persistent_volumes/delete` | ✅ | `["name"]`; `environment.manage`, refused to namespace-restricted users; missing volumes ignored | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| PUT | `/api/kubernetes/{id}/persistent_volumes/{name}/reclaim_policy` | ✅ | `{reclaimPolicy: Retain/Delete/Recycle}`; `environment.manage` | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| PUT | `/api/kubernetes/{id}/storage_classes/{name}/default` | ✅ | sets `storageclass.kubernetes.io/is-default-class`, unsets it on the others; `environment.manage` | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| PUT | `/api/kubernetes/{id}/persistent_volume_claims/resize` | ✅ | reference form `{name, namespace, newSize}` → 204; same rules as the per-claim route | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| PUT | `/api/kubernetes/{id}/persistent_volumes/reclaim_policy` | ✅ | reference form `{name, reclaimPolicy}` → 204; `environment.manage` | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| POST | `/api/kubernetes/{id}/storage_classes/delete` | ✅ | `["name"]`; `environment.manage`; missing classes ignored | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| GET | `/api/kubernetes/{id}/namespaces/{ns}/service_accounts/{name}` | ✅ | service account (camelCase, as `/serviceaccounts`) | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| GET/PUT | `/api/kubernetes/{id}/namespaces/{ns}/service_accounts/{name}/image_pull_secrets` | ✅ | GET: secret names (ours; the reference documents PUT only); PUT: `{secretNames: [...]}` (reference API docs, CE 2.45.5), `["name"]` or `{imagePullSecrets: [name or {name}]}` replaces the list, returns the account; needs `resource.create` | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| GET/POST | `/api/endpoint_groups` | ✅ | `AssociatedEndpoints` moves environments; access policies via role bindings | `docker_proxy.rs::groups_tags_and_endpoint_updates` |
| GET/PUT/DELETE | `/api/endpoint_groups/{id}` | ✅ | Unassigned (1) cannot be deleted; members go back to it; PUT takes access policies | `docker_proxy.rs::groups_tags_and_endpoint_updates` |
| PUT/DELETE | `/api/endpoint_groups/{id}/endpoints/{endpointId}` | ✅ | | `docker_proxy.rs::groups_tags_and_endpoint_updates` |
| GET/POST | `/api/tags` | ✅ | `Endpoints`/`EndpointGroups` maps | `docker_proxy.rs::groups_tags_and_endpoint_updates` |
| DELETE | `/api/tags/{id}` | ✅ | | |

## Stacks

| Method | Path | Status | Notes | Test |
|---|---|---|---|---|
| POST | `/api/stacks/create/standalone/string` | ✅ | async (Status 3), 409 on concurrent operation | `stacks.rs::*` |
| POST | `/api/stacks/create/swarm/{string,file,repository}`, legacy `type=1` | ✅ | `docker stack deploy --with-registry-auth` against a Swarm manager; `SwarmID` checked when given; variables passed through the environment (`DOCKER_*`, `PATH`, `HOME` refused); update `Prune` → `--prune`; stop/delete → `stack rm` | `stacks.rs::swarm_stacks_run_stack_deploy` |
| POST | `/api/stacks?type=2&method=string` | ✅ | legacy alias (compose only) | `stacks.rs::compose_lifecycle_against_local_docker` |
| GET | `/api/stacks`, `/api/stacks/{id}`, `/api/stacks/{id}/file` | ✅ | filtered by environment access | `stacks.rs::*` |
| PUT | `/api/stacks/{id}` | ✅ | file, env, `PullImage`/`RepullImageAndRedeploy` | `stacks.rs::compose_lifecycle_against_local_docker` |
| POST | `/api/stacks/{id}/start`, `/stop` | ✅ | | `stacks.rs::compose_lifecycle_against_local_docker` |
| POST | `/api/stacks/{id}/migrate?endpointId=` | ✅ | `{EndpointID, SwarmID, Name}`; deploys on the target first, then removes from the source (rolled back if that fails); ownership follows; needs `delete` on the source and `stack.deploy` on the target | `stacks.rs::migrate_moves_a_stack_between_environments` |
| PUT | `/api/stacks/{id}/associate?endpointId=&swarmId=&orphanedRunning=` | ✅ | admin; stacks are removed with their environment (and the importer skips orphans), so none is orphaned: an existing stack is a 400, a missing one a 404 | `http.rs::public_settings_and_system_info` |
| DELETE | `/api/stacks/{id}` | ✅ | `compose down`, then files and record | `stacks.rs::compose_lifecycle_against_local_docker` |
| POST | `/api/stacks/create/standalone/repository`, `/kubernetes/repository`, legacy `method=repository` | ✅ | https/http remotes only; credentials via askpass (never in URLs or logs); entry file must stay inside the clone (symlinks refused); `AdditionalFiles` refused for now | `git_stacks.rs::*` |
| PUT | `/api/stacks/{id}/git/redeploy` | ✅ | new reference, credentials, env; `Prune` for manifests | `git_stacks.rs::*` |
| POST | `/api/stacks/{id}/git` | ✅ | settings and `AutoUpdate` (interval ≥ 1m, webhook UUID) without redeploy | `git_stacks.rs::*` |
| POST | `/api/stacks/webhooks/{uuid}` | ✅ | unauthenticated; redeploys with the permissions of the user who last deployed | `git_stacks.rs::git_stack_create_webhook_redeploy_and_auto_update` |
| — | auto-update polling | ✅ | `git ls-remote` every interval, redeploy on change | `git_stacks.rs::git_stack_create_webhook_redeploy_and_auto_update` |
| POST | `/api/stacks/create/standalone/file` | ✅ | multipart `Name`, `Env` (JSON), `file` | `docker_proxy.rs::compose_stack_from_file_upload` |
| POST | `/api/stacks/create/kubernetes/string`, `/api/stacks?type=3&method=string` | ✅ | server-side apply, prune on update | `kube_stacks.rs` (ignored, needs k3s) |
| POST | `/api/stacks/create/kubernetes/url` | ✅ | `{StackName, Namespace, ManifestURL}`; http(s) only, 5 MiB cap, 30 s timeout, must parse as a manifest; `ComposeFormat: true` → 400; then as `create/kubernetes/string` | `kube_compat.rs::kubernetes_helpers_storage_and_policies` (ignored, k3s) |
| POST | `/api/stacks/webhooks/{uuid}` (compose/Swarm stacks stored as a file) | ✅ | `Webhook` (UUID) on the create bodies and on `PUT /api/stacks/{id}` (`""` removes it); unauthenticated call → 202, pulls the images and redeploys the stored file with the permissions of the user who last deployed it (security settings re-checked); Kubernetes file stacks: not offered | `stacks.rs::compose_lifecycle_against_local_docker` (ignored, Docker) |

## GitOps (ADR 0017)

| Method | Path | Status | Notes | Test |
|--------|------|--------|-------|------|
| GET | `/api/gitops/sources` | ✅ | visible sources (admins: all; others: public, owned or shared, never `administratorsOnly`) with `usedBy`/`environments`; `search`, `status`, `type`, `sort`, `order`, `start`, `limit`, total in `X-Total-Count`; Git stack repositories without a source get a private one (owner: the stack's creator, credentials copied) | `gitops.rs::sources_workflows_and_preview` |
| GET | `/api/gitops/sources/summary` | ✅ | counts per status | `gitops.rs::sources_workflows_and_preview` |
| POST | `/api/gitops/sources/git` | ✅ | 201 `portainer.Source`, checked once (`git ls-remote`); `administratorsOnly` for admins only; 409 on a taken name | `gitops.rs::sources_workflows_and_preview` |
| POST | `/api/gitops/sources/test` | ✅ | `{success, error}` for unsaved settings; http(s) only | `gitops.rs::sources_workflows_and_preview` |
| GET/PUT/DELETE | `/api/gitops/sources/{id}` | ✅ | detail without the password; update/delete by owner or admin; empty password keeps the stored one; delete is 409 while a stack or custom template uses the repository | `gitops.rs::sources_workflows_and_preview` |
| PUT | `/api/gitops/sources/{id}/access` | ✅ | admin; `{public, users, teams}` | `gitops.rs::sources_workflows_and_preview` |
| POST | `/api/gitops/sources/{id}/test` | ✅ | stored settings (recorded as status) by anyone who sees it; overrides only owner/admin (not recorded) | `gitops.rs::sources_workflows_and_preview` |
| GET | `/api/gitops/sources/{id}/workflows` | ✅ | visible Git stacks with the source's URL | `gitops.rs::sources_workflows_and_preview` |
| GET | `/api/gitops/workflows`, `/workflows/{id}`, `/workflows/summary` | ✅ | one workflow per visible Git stack; phases source (source status, or error after a failed auto-update), artifact (stack status), target (environment snapshot); overall = worst; filters `status`, `type`, `platform`, `endpointIds`; no edge stack workflows | `gitops.rs::sources_workflows_and_preview` |
| POST | `/api/gitops/repo/file/preview` | ✅ | `{FileContent}`; `sourceID` uses the source's credentials (visibility checked) or `repository` + credentials; ≤ 1 MiB, paths and symlinks may not leave the repository | `gitops.rs::sources_workflows_and_preview` |

## Native API (`/api/crane/*`, not part of the compatible surface)

| Method | Path | Notes | Test |
|---|---|---|---|
| GET/POST/DELETE | `/api/crane/environments[/{id}]` | kinds `docker_edge_agent`/`kubernetes_edge_agent`: create with `url` (server URL for agents), optional `tunnel_addr`, `checkin_interval`, `edge_id` (a UUID; default random); read `edge {edge_key, edge_id (administrators only), associated, checkin_interval, last_check_in, heartbeat, tunnel, agent_version, server_url, tunnel_addr}` | `docker_proxy.rs::*`, `src/tunnel/e2e.rs::edge_environment_through_the_tunnel` |
| POST | `/api/crane/environments/{id}/nodes/{node}/{cordon,uncordon,drain}` | environment manage | |
| GET/PUT | `/api/crane/environments/{id}/namespaces/{ns}/access` | admin | `docker_proxy.rs::kubernetes_namespace_access_for_standard_users` |
| GET/POST/PUT/DELETE | `/api/crane/projects[/{id}]` | ADR 0018; reads: the projects whose namespaces the caller reaches (namespace-restricted users get only their granted namespaces, 404 otherwise); writes admin: `{name, description, environment_id (Kubernetes), namespaces (1..50), links [{label, url (http/https)}] (≤ 20), resources [{namespace (one of namespaces), kind (deployment/statefulset/daemonset/cronjob), name}] (≤ 500; none in a namespace = all of it)}`, names unique | `docker_proxy.rs::projects_are_listed_to_users_who_reach_their_namespaces` |
| GET | `/api/crane/projects/managed` | ADR 0019: projects whose alert channels the caller manages (administrators; leaders of a team with access) and the namespaces they reach | `docker_proxy.rs::project_resources_and_leader_managed_channels` |
| GET/POST/PUT/DELETE | `/api/crane/projects/{id}/channels[/{channel}]`, `POST …/{channel}/test` | ADR 0019: project alert channels, same body as notification channels; administrators and leaders of a team with access (403 otherwise, 404 when the project is not visible); non-administrators only public addresses; ≤ 20 per project, names unique per project | `docker_proxy.rs::project_resources_and_leader_managed_channels` |
| GET/POST/DELETE | `/api/crane/role-bindings[/{id}]` | admin | `docker_proxy.rs::rbac_limits_standard_users` |
| POST | `/api/crane/teams` | admin | |
| GET/POST/DELETE | `/api/crane/sso/identities[/{id}]` | admin allow-list | `sso.rs::*` |
| GET | `/api/auth/oauth/oidc/{login,callback}` | generic OpenID Connect provider (`--oidc-*` flags; discovery, PKCE, nonce, verified emails only); `/api/crane/auth/providers` adds `name` | `sso.rs::generic_oidc_provider_uses_discovery_and_the_allow_list`, `sso.rs::generic_oidc_ignores_unverified_emails` |
| GET/POST/PUT/DELETE | `/api/crane/sso/domain-rules[/{id}]` | admin; `{provider, domain | org (GitHub), team_id, enabled}`, disabled by default (ADR 0006) | `sso.rs::domain_rule_creates_a_request_an_admin_approves` |
| GET/DELETE | `/api/crane/sso/pending[/{id}]`, POST `/api/crane/sso/pending/{id}/approve` | admin; sign-ins that matched a rule; approve creates the user (no password, subject pinned, rule's team), reject deletes the request | `sso.rs::domain_rule_creates_a_request_an_admin_approves`, `sso.rs::organisation_rule_asks_github_for_orgs` |
| GET | `/api/crane/auth/providers` | public | `sso.rs::*` |
| GET | `/api/crane/activity?before=&limit=&user=&environmentId=&since=&until=&search=` | admin; newest first, `limit` ≤ 1000 | `http.rs::mutations_are_recorded_in_the_activity_log`, `http.rs::logs_filter_and_export_as_csv` |
| GET | `/api/crane/activity/export` | admin; same filters, CSV (RFC 3339 times, environment id and name, formula-safe fields), up to 200k rows (`X-Truncated: true` beyond) | `http.rs::logs_filter_and_export_as_csv` |
| GET | `/api/crane/auth-log[/export]` | admin; sign-in attempts (user, origin, method, result, reason), same filters plus `result=success|failure`, JSON or CSV; exports set `X-Truncated: true` at the 200k-row cap | `http.rs::logs_filter_and_export_as_csv` |
| GET | `/api/crane/notifications?before=&limit=&unread=true&level=` | any user; newest first, `limit` ≤ 200, `level` is a minimum; scoped to the user's environments, environment-less events for admins only (ADR 0016) | `notifications.rs::visibility_follows_environment_access`, `notifications.rs::read_state_unread_count_and_filters` |
| GET | `/api/crane/notifications/unread-count` | any user; `{unread, lastReadId}` | `notifications.rs::read_state_unread_count_and_filters` |
| POST | `/api/crane/notifications/read` | `{"upTo": id}` or `{}` (all); the mark never moves backwards | `notifications.rs::read_state_unread_count_and_filters` |
| GET/POST/PUT/DELETE | `/api/crane/notification-channels[/{id}]` | admin; webhooks (`generic`, `slack`, `discord`, `google_chat`), min level, kinds, enabled; the URL is encrypted and returned masked | `notifications.rs::channels_mask_the_url_and_deliver_each_format` |
| POST | `/api/crane/notification-channels/{id}/test` | admin; sends a test message now, returns `{ok, error, channel}` | `notifications.rs::channels_mask_the_url_and_deliver_each_format` |
| GET | `/api/crane/system/info` | | |

## Websockets

| Method | Path | Status | Notes | Test |
|---|---|---|---|---|
| GET | `/api/websocket/exec?endpointId=&id=` | ✅ | binary frames; `{"type":"resize"}` control frame; through agents via their `/websocket/exec` (signed, Swarm node targeted) | `exec_ws.rs::exec_round_trip_over_websocket`, `agent.rs::console_through_the_agent` (ignored, `CRANE_TEST_AGENT`) |
| GET | `/api/websocket/pod?endpointId=&namespace=&podName=&container=&command=` | ✅ | same framing as exec | `pod_ws.rs` (ignored, needs k3s) |
| GET | `/api/websocket/attach?endpointId=&id=` | ✅ | container id or name; raw stream; resize via control frame; through agents via their `/websocket/attach` | `exec_ws.rs::attach_round_trip_over_websocket` (ignored, local Docker), `agent.rs::console_through_the_agent` (ignored, `CRANE_TEST_AGENT`) |

## Registries, settings, templates

| Method | Path | Status | Notes | Test |
|---|---|---|---|---|
| GET/POST | `/api/registries` | ✅ | password write-only, stored encrypted; per-environment access via `/api/endpoints/{id}/registries/{registry}` | `docker_proxy.rs::registries_crud_and_pull_credentials` |
| POST | `/api/registries/ping` | ✅ | administrators; `GET /v2/` following Basic or Bearer token challenges; `Id` reuses the stored password; 204, 400 (refused/needs auth), 502 (unreachable); `TLSSkipVerify` | `docker_proxy.rs::registry_ping_follows_token_challenges` |
| POST | `/api/registries/{id}/configure` | ✅ | admin; `{Authentication, Username, Password, Region, TLS, TLSSkipVerify, TLSCACertFile, TLSCertFile, TLSKeyFile}` (files as base64, PEM text or byte arrays) → 204; stored encrypted and used by registry browsing instead of the pull credentials; PEM checked (400); not read from imported `portainer.db` files | `registry_browse.rs::management_configuration_drives_browsing` |
| GET/PUT/DELETE | `/api/registries/{id}` | ✅ | empty password on update keeps the stored one | `docker_proxy.rs::registries_crud_and_pull_credentials` |
| — | pull credentials | ✅ | `images/create` gets `X-Registry-Auth` by image host, or from an upstream `{"registryId": N}` reference; compose gets a temporary `config.json` | `stacks.rs::private_registry_pulls_and_compose_deploys` (ignored, local registry) |
| — | build credentials | ✅ | `POST /build` through the Docker proxy streams the context and gets `X-Registry-Config` with the stored credentials (unless the client sent one) | `docker_proxy.rs::registries_crud_and_pull_credentials` |
| GET | `/api/crane/registries/{id}/catalog?last=&n=` | ✅ | native; administrators; one page of `/v2/_catalog` → `{repositories, next}` (`next` from the `Link` header); registries that do not list (Docker Hub) → 409, open by name | `registry_browse.rs::browse_tags_manifests_and_delete` |
| GET | `/api/crane/registries/{id}/tags?repository=` | ✅ | native; administrators; follows `Link` pages (up to 20 × 1000) → `{repository, tags, truncated}` | `registry_browse.rs::browse_tags_manifests_and_delete` |
| GET/DELETE | `/api/crane/registries/{id}/manifest?repository=&reference=` | ✅ | native; administrators; GET: digest, media type, `index` platforms (attestations skipped) or `image` created/platform/layers from the config blob; DELETE resolves the tag's digest and deletes the manifest (every tag sharing it goes); 409 when the registry refuses deletes. Basic and Bearer challenges answered per scope with the stored credentials | `registry_browse.rs::browse_tags_manifests_and_delete` |
| — | ECR registries (type 7) | ✅ | `Username`/`Password` are an access key pair; the server calls `GetAuthorizationToken` (SigV4, region from `<account>.dkr.ecr.<region>.amazonaws.com`) and uses the 12 h token for pulls, compose, browsing and `/api/registries/ping`; cached per registry until 5 min before expiry, forgotten on update/delete; a failing exchange skips that registry instead of failing every pull | `ecr.rs::ecr_access_keys_become_cached_registry_tokens` |

## Data import (not an endpoint)

`--import-portainer <dir>` (`--import-key-file` for `portainer.edb`) imports schema
2.19–2.45 data on first start into an empty database: users (bcrypt hashes kept), teams,
memberships, groups, tags, environments (same ids; TLS files re-encrypted), access
policies, API keys (digests kept), compose and Kubernetes stacks (files copied), instance
id, registries (passwords re-encrypted) and the agent signing key. Test: `import.rs::*`, `crates/crane-migrate/tests/*`.

`--import-from-url <url>` (`--import-api-key-file`, `--admin-password-file`,
`--import-tls-skip-verify`) imports a running instance through this same compatible API
when its data directory is not reachable: users, teams, memberships, tags, groups,
environments, access policies, registries and stack files. The API does not serve
secrets, so user passwords, API keys, TLS files, registry passwords and the agent key
are not imported (the report lists each); the importing administrator gets the
password from `--admin-password-file`; LDAP settings neither (the offline import brings
them, ADR 0009). Test: `import.rs::imports_through_the_api_of_a_running_instance`
(container-crane as the source).

## MCP (container-crane specific, ADR 0014)

| Method | Path | Status | Notes | Test |
|---|---|---|---|---|
| POST | `/mcp` | ✅ | Streamable HTTP, stateless; `X-API-Key` or `Authorization` only (no cookie); 23 tools calling the API in process; `McpEnabled`/`McpWriteTools` settings; management tools only for granted users | `docker_proxy.rs::mcp_tools_act_as_the_caller` |
| GET | `/api/crane/mcp/write-grants` | ✅ | admin: `{global, roles, teams, users}` | `docker_proxy.rs::mcp_tools_act_as_the_caller` |
| PUT | `/api/crane/mcp/write-grants/{user\|team\|role}/{id}` | ✅ | admin, `{enabled}`; role 1 administrators, 2 standard users; grants removed with their user/team | `docker_proxy.rs::mcp_tools_act_as_the_caller`, store `mcp::grants_round_trip` |
| GET | `/api/crane/mcp/write-access[?user_id=]` | ✅ | effective access and the grants behind it (other users: admin) | `docker_proxy.rs::mcp_tools_act_as_the_caller` |
