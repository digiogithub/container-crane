//! HTTP routes.
//!
//! - `/api/*`: the Portainer-compatible API (DTOs from `crane-compat`), ADR 0008.
//! - `/api/crane/*`: the native API.
//! - `/healthz`: liveness probe.

pub mod activity;
mod agent_target;
mod auth;
mod backup;
mod backup_s3;
mod docker_extra;
mod edge;
mod edge_async;
mod environments;
pub mod error;
pub mod gitops;
mod groups;
mod helm;
mod kube_compat;
mod kubeconfig;
pub(crate) mod ldap;
pub(crate) mod mcp_access;
mod notifications;
mod ownership;
pub(crate) mod projects;
mod registries;
mod registry_browse;
mod security;
mod ssl;
mod sso;
pub mod stacks;
mod system;
mod teams;
mod templates;
mod users;
mod webhooks;
mod ws;

use axum::Router;
use axum::routing::{any, delete, get, post, put};
use tower_http::trace::TraceLayer;

use crate::state::AppState;

/// Whether an edge environment's agent polled recently (for background jobs).
pub fn edge_heartbeat(state: &AppState, env: i64, checkin: u64) -> bool {
    edge::heartbeat(state, env, checkin)
}

/// Builds the complete router.
/// The HTTP API plus `/mcp`, whose tools call the API in process (ADR 0014).
pub fn router(state: AppState) -> Router {
    let api = api_router(state.clone());
    crate::mcp::router(state, api.clone()).merge(api)
}

fn api_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/status", get(system::status))
        .route("/api/system/status", get(system::status))
        .route("/api/system/version", get(system::version))
        .route("/api/system/info", get(system::compat_info))
        .route("/api/system/nodes", get(system::nodes))
        .route("/api/motd", get(system::motd))
        .route("/api/kubernetes/config", get(kubeconfig::kubeconfig))
        .route("/api/registries", get(registries::list).post(registries::create))
        .route("/api/registries/ping", post(registries::ping))
        .route("/api/registries/{id}/configure", post(registries::configure))
        .route("/api/ssl", get(ssl::get).put(ssl::update))
        .route("/api/resource_controls", post(ownership::create_control))
        .route("/api/resource_controls/{id}", put(ownership::update_control).delete(ownership::delete_control))
        .route("/api/registries/{id}", get(registries::get).put(registries::update).delete(registries::delete))
        .route("/api/crane/registries/{id}/catalog", get(registry_browse::catalog))
        .route("/api/crane/registries/{id}/tags", get(registry_browse::tags))
        .route(
            "/api/crane/registries/{id}/manifest",
            get(registry_browse::manifest).delete(registry_browse::delete_manifest),
        )
        .route("/api/settings/public", get(system::public_settings))
        .route("/api/settings", get(system::settings).put(system::update_settings))
        .route("/api/ldap/check", post(ldap::check))
        .route("/api/auth", post(auth::login))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/users/admin/check", get(users::admin_check))
        .route("/api/users/admin/init", post(users::admin_init))
        .route("/api/backup", post(backup::backup))
        .route(
            "/api/backup/s3/settings",
            get(backup_s3::get_settings).put(backup_s3::update_settings).post(backup_s3::update_settings),
        )
        .route("/api/backup/s3/execute", post(backup_s3::execute))
        .route("/api/backup/s3/status", get(backup_s3::status))
        .route("/api/backup/s3/backups", get(backup_s3::list))
        .route("/api/backup/s3/restore", post(backup_s3::restore))
        .route("/api/upload/tls/{certificate}", post(groups::upload_tls))
        .route("/api/endpoints/{id}/settings", put(security::update))
        .route("/api/templates", get(templates::app_templates))
        .route("/api/templates/{id}/file", post(templates::app_template_file))
        .route("/api/custom_templates", get(templates::list))
        .route("/api/custom_templates/create/string", post(templates::create_string))
        .route("/api/custom_templates/create/file", post(templates::create_file))
        .route("/api/custom_templates/create/repository", post(templates::create_repository))
        .route("/api/custom_templates/{id}", get(templates::get).put(templates::update).delete(templates::delete))
        .route("/api/custom_templates/{id}/file", get(templates::file))
        .route("/api/custom_templates/{id}/git_fetch", put(templates::git_fetch))
        .route("/api/restore", post(backup::restore).layer(axum::extract::DefaultBodyLimit::max(1 << 30)))
        .route("/api/users", get(users::list).post(environments::create_user))
        .route("/api/users/{id}", get(users::get).put(users::update).delete(users::delete))
        .route("/api/users/{id}/passwd", put(users::passwd))
        .route("/api/users/me", get(users::me))
        .route("/api/users/{id}/effective-access", get(environments::user_effective_access))
        .route(
            "/api/endpoints",
            get(environments::compat_list).post(environments::compat_create).delete(environments::delete_batch),
        )
        .route("/api/endpoints/snapshot", post(environments::compat_snapshot_all))
        .route("/api/endpoints/summary", get(environments::summary))
        .route("/api/endpoints/relations", put(groups::update_relations))
        .route(
            "/api/endpoints/{id}",
            get(environments::compat_get).put(groups::update_endpoint).delete(environments::delete),
        )
        .route("/api/endpoints/{id}/snapshot", post(environments::compat_snapshot))
        // Edge agents (authenticated by their edge ID).
        .route("/api/endpoints/{id}/edge/status", get(edge::status))
        .route("/api/endpoints/{id}/association", put(edge::disassociate))
        .route("/api/endpoints/{id}/edge/stacks/{stack}", get(edge::nothing_here))
        .route("/api/endpoints/{id}/edge/jobs/{job}/logs", post(edge::nothing_here))
        .route("/api/edge_stacks/{stack}/status", put(edge::nothing_here))
        .route("/api/edge_configurations/{config}/files", get(edge::nothing_here))
        .route("/api/edge_configurations/{config}/{state}", put(edge::nothing_here))
        .route("/api/endpoints/global-key", post(edge::unsupported_mode))
        .route("/api/endpoints/edge/async", post(edge_async::poll))
        .route("/api/endpoints/{id}/docker/{*path}", any(environments::docker_proxy))
        .route("/api/docker/{id}/dashboard", get(docker_extra::dashboard))
        .route("/api/docker/{id}/images", get(docker_extra::images))
        .route("/api/endpoints/{id}/forceupdateservice", put(webhooks::force_update))
        .route("/api/webhooks", get(webhooks::list).post(webhooks::create))
        .route("/api/webhooks/{id}", put(webhooks::update).delete(webhooks::delete).post(webhooks::execute))
        .route("/api/docker/{id}/containers/{container}/recreate", post(docker_extra::recreate))
        .route("/api/docker/{id}/containers/{container}/gpus", get(docker_extra::gpus))
        .route("/api/endpoints/{id}/kubernetes/{*path}", any(environments::kubernetes_proxy))
        .route("/api/endpoints/{id}/kubernetes/helm", get(helm::releases).post(helm::install))
        .route("/api/endpoints/{id}/kubernetes/helm/{release}", get(helm::release).delete(helm::uninstall))
        .route("/api/endpoints/{id}/kubernetes/helm/{release}/history", get(helm::history))
        .route("/api/endpoints/{id}/kubernetes/helm/{release}/rollback", post(helm::rollback))
        .route("/api/templates/helm", get(helm::charts))
        .route("/api/templates/helm/{command}", get(helm::chart_info))
        .route("/api/users/{id}/helm/repositories", get(helm::repositories).post(helm::add_repository))
        .route("/api/users/{id}/helm/repositories/{repo}", delete(helm::delete_repository))
        .route("/api/teams", get(teams::list).post(teams::create))
        .route("/api/teams/{id}", get(teams::get).put(teams::update).delete(teams::delete))
        .route("/api/teams/{id}/memberships", get(teams::team_memberships))
        .route("/api/users/{id}/memberships", get(teams::user_memberships))
        .route("/api/team_memberships", get(teams::list_memberships).post(teams::create_membership))
        .route(
            "/api/team_memberships/{id}",
            axum::routing::put(teams::update_membership).delete(teams::delete_membership),
        )
        .route("/api/tags", get(groups::list_tags).post(groups::create_tag))
        .route("/api/tags/{id}", delete(groups::delete_tag))
        .route("/api/endpoint_groups", get(groups::list_groups).post(groups::create_group))
        .route(
            "/api/endpoint_groups/{id}",
            get(groups::get_group).put(groups::update_group).delete(groups::delete_group),
        )
        .route(
            "/api/endpoint_groups/{id}/endpoints/{endpoint_id}",
            axum::routing::put(groups::add_to_group).delete(groups::remove_from_group),
        )
        .route("/api/crane/environments/{id}/nodes/{node}/{action}", post(environments::node_action))
        .route("/api/crane/notifications", get(notifications::list))
        .route("/api/crane/notifications/unread-count", get(notifications::unread_count))
        .route("/api/crane/notifications/read", post(notifications::mark_read))
        .route(
            "/api/crane/notification-channels",
            get(notifications::list_channels).post(notifications::create_channel),
        )
        .route(
            "/api/crane/notification-channels/{id}",
            put(notifications::update_channel).delete(notifications::delete_channel),
        )
        .route("/api/crane/notification-channels/{id}/test", post(notifications::test_channel))
        .route("/api/crane/projects/managed", get(projects::managed))
        .route(
            "/api/crane/projects/{id}/channels",
            get(notifications::list_project_channels).post(notifications::create_project_channel),
        )
        .route(
            "/api/crane/projects/{id}/channels/{channel}",
            put(notifications::update_project_channel).delete(notifications::delete_project_channel),
        )
        .route("/api/crane/projects/{id}/channels/{channel}/test", post(notifications::test_project_channel))
        .route("/api/crane/activity", get(activity::list))
        .route("/api/crane/activity/export", get(activity::export))
        .route("/api/crane/auth-log", get(activity::auth_log))
        .route("/api/crane/auth-log/export", get(activity::auth_log_export))
        .route("/api/crane/projects", get(projects::list).post(projects::create))
        .route("/api/crane/projects/{id}", get(projects::get).put(projects::update).delete(projects::delete))
        .route(
            "/api/crane/environments/{id}/namespaces/{ns}/access",
            get(environments::get_namespace_access).put(environments::put_namespace_access),
        )
        .route("/api/stacks", get(stacks::list).post(stacks::create_legacy))
        .route("/api/stacks/create/standalone/string", post(stacks::create_standalone_string))
        .route("/api/stacks/create/kubernetes/string", post(stacks::create_kubernetes_string))
        .route("/api/stacks/create/kubernetes/url", post(stacks::create_kubernetes_url))
        .route("/api/stacks/create/standalone/repository", post(stacks::create_repository_standalone))
        .route("/api/stacks/create/standalone/file", post(stacks::create_standalone_file))
        .route("/api/stacks/create/swarm/string", post(stacks::create_swarm_string))
        .route("/api/stacks/create/swarm/file", post(stacks::create_swarm_file))
        .route("/api/stacks/create/swarm/repository", post(stacks::create_repository_swarm))
        .route("/api/stacks/create/kubernetes/repository", post(stacks::create_repository_kubernetes))
        .route("/api/stacks/{id}/git", post(stacks::git_update))
        .route("/api/stacks/{id}/git/redeploy", put(stacks::git_redeploy))
        .route("/api/stacks/webhooks/{webhook}", post(stacks::webhook))
        .route("/api/stacks/{id}", get(stacks::get).put(stacks::update).delete(stacks::delete))
        .route("/api/gitops/sources", get(gitops::list_sources))
        .route("/api/gitops/sources/summary", get(gitops::sources_summary))
        .route("/api/gitops/sources/git", post(gitops::create_source))
        .route("/api/gitops/sources/test", post(gitops::test_new))
        .route(
            "/api/gitops/sources/{id}",
            get(gitops::get_source).put(gitops::update_source).delete(gitops::delete_source),
        )
        .route("/api/gitops/sources/{id}/access", put(gitops::update_access))
        .route("/api/gitops/sources/{id}/test", post(gitops::test_stored))
        .route("/api/gitops/sources/{id}/workflows", get(gitops::source_workflows))
        .route("/api/gitops/workflows", get(gitops::list_workflows))
        .route("/api/gitops/workflows/summary", get(gitops::workflows_summary))
        .route("/api/gitops/workflows/{id}", get(gitops::get_workflow))
        .route("/api/gitops/repo/file/preview", post(gitops::preview))
        .route("/api/stacks/{id}/file", get(stacks::file))
        .route("/api/stacks/{id}/associate", put(stacks::associate))
        .route("/api/stacks/name/{name}", delete(stacks::delete_by_name))
        .route("/api/roles", get(environments::roles))
        .route("/api/endpoints/{id}/registries", get(registries::for_environment))
        .route("/api/endpoints/{id}/dockerhub/{registry}", get(registries::dockerhub_limits))
        .route("/api/endpoints/{id}/registries/{registry}", put(registries::set_access))
        .route("/api/endpoints/delete", post(environments::delete_batch))
        .route("/api/stacks/{id}/start", post(stacks::start))
        .route("/api/stacks/{id}/stop", post(stacks::stop))
        .route("/api/stacks/{id}/migrate", post(stacks::migrate))
        .route("/api/websocket/exec", get(ws::exec))
        .route("/api/websocket/attach", get(ws::attach))
        .route("/api/websocket/pod", get(ws::pod))
        .route("/api/websocket/kubernetes-shell", get(ws::kubectl_shell))
        .route("/api/crane/environments", get(environments::list).post(environments::create))
        .route("/api/crane/environments/{id}", delete(environments::delete))
        .route("/api/crane/role-bindings", get(environments::list_bindings).post(environments::put_binding))
        .route("/api/crane/role-bindings/{id}", delete(environments::delete_binding))
        .route("/api/crane/teams", post(environments::create_team))
        .route("/api/users/{id}/tokens", get(users::list_tokens).post(users::create_token))
        .route("/api/users/{id}/tokens/{key_id}", delete(users::delete_token))
        .route("/api/auth/oauth/{provider}/login", get(sso::login))
        .route("/api/auth/oauth/{provider}/callback", get(sso::callback))
        .route("/api/crane/auth/providers", get(sso::providers))
        .route("/api/crane/sso/identities", get(sso::list_identities).post(sso::add_identity))
        .route("/api/crane/sso/identities/{id}", delete(sso::delete_identity))
        .route("/api/crane/mcp/write-grants", get(mcp_access::list))
        .route("/api/crane/mcp/write-grants/{kind}/{id}", put(mcp_access::set))
        .route("/api/crane/mcp/write-access", get(mcp_access::access))
        .route("/api/crane/sso/domain-rules", get(sso::list_rules).post(sso::create_rule))
        .route("/api/crane/sso/domain-rules/{id}", put(sso::update_rule).delete(sso::delete_rule))
        .route("/api/crane/sso/pending", get(sso::list_pending))
        .route("/api/crane/sso/pending/{id}", delete(sso::reject_pending))
        .route("/api/crane/sso/pending/{id}/approve", post(sso::approve_pending))
        .route("/api/crane/system/info", get(system::info))
        .merge(kube_compat::routes())
        .fallback(system::not_found)
        .layer(axum::middleware::from_fn_with_state(state.clone(), activity::record))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
