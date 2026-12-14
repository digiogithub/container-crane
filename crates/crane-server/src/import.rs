//! Applies an import plan (crane-migrate) to our store: same ids, bcrypt hashes and API
//! key digests kept, TLS material and secrets re-encrypted with our key, stack files
//! copied. Writes a report to `<data>/import-report.json`.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use crane_core::model::{EnvironmentKind, GlobalRole};
use crane_docker::engine::TlsMaterial;
use crane_migrate::portainer::{API_BUCKETS, ApiSnapshot, Plan, Source};
use crane_store::crypto::SecretBox;
use crane_store::{EnvVar, NewEnvironment, NewStack, NewUser, Store};
use serde::Serialize;

const MARKER: &str = "imported_from";

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub source: String,
    pub schema_version: String,
    pub users: usize,
    pub teams: usize,
    pub environments: usize,
    pub groups: usize,
    pub tags: usize,
    pub role_bindings: usize,
    pub api_keys: usize,
    pub stacks: usize,
    pub registries: usize,
    pub resource_controls: usize,
    /// LDAP settings imported.
    pub ldap: bool,
    pub warnings: Vec<String>,
}

/// Maps a path recorded by the source (absolute, under its `/data`) into `dir`.
fn source_path(dir: &Path, recorded: &str) -> PathBuf {
    let rel = recorded.strip_prefix("/data/").or_else(|| recorded.strip_prefix("/data")).unwrap_or(recorded);
    dir.join(rel.trim_start_matches('/'))
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let target = to.join(entry.file_name());
        if ty.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Runs the import if configured. Returns the report when something was imported.
pub async fn run(
    store: &Store,
    secrets: &SecretBox,
    data: &Path,
    dir: &Path,
    key_file: Option<&Path>,
) -> anyhow::Result<Option<Report>> {
    if let Some(from) = store.setting::<String>(MARKER).await? {
        tracing::info!(%from, "data already imported; skipping --import-portainer");
        return Ok(None);
    }
    if store.count_users().await? > 0 {
        bail!("--import-portainer needs an empty container-crane database, but this one already has users");
    }
    let (db_path, encrypted) = match (dir.join("portainer.edb"), dir.join("portainer.db")) {
        (edb, _) if edb.exists() => (edb, true),
        (_, db) if db.exists() => (db, false),
        _ => bail!("no portainer.db or portainer.edb in {}", dir.display()),
    };
    let key = match (encrypted, key_file) {
        (true, Some(k)) => Some(std::fs::read(k).with_context(|| format!("reading key file {}", k.display()))?),
        (true, None) => bail!("{} is encrypted: pass --import-key-file", db_path.display()),
        (false, _) => None,
    };
    let bytes = std::fs::read(&db_path).with_context(|| format!("reading {}", db_path.display()))?;
    let plan = Source::open(bytes, key.as_deref())?.plan()?;
    let mut report = apply(store, secrets, data, Some(dir), plan).await?;
    report.source = db_path.display().to_string();
    finish(store, data, report).await
}

async fn finish(store: &Store, data: &Path, report: Report) -> anyhow::Result<Option<Report>> {
    store.set_setting(MARKER, &report.source).await?;
    std::fs::write(data.join("import-report.json"), serde_json::to_vec_pretty(&report)?)?;
    for w in &report.warnings {
        tracing::warn!(warning = %w, "import");
    }
    tracing::info!(
        users = report.users,
        environments = report.environments,
        stacks = report.stacks,
        "import finished; report in import-report.json"
    );
    Ok(Some(report))
}

/// Fetches a snapshot through the compatible API of a running instance.
async fn snapshot(url: &str, key: &str, skip_verify: bool) -> anyhow::Result<(ApiSnapshot, i64)> {
    let base = url.trim_end_matches('/');
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        bail!("--import-from-url must be an http(s) URL");
    }
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .danger_accept_invalid_certs(skip_verify)
        .user_agent(concat!("container-crane/", env!("CARGO_PKG_VERSION")))
        .build()?;
    let get = |path: String| {
        let http = http.clone();
        let url = format!("{base}{path}");
        async move {
            let res = http.get(&url).header("X-API-Key", key).send().await.with_context(|| format!("GET {path}"))?;
            let status = res.status();
            if !status.is_success() {
                bail!("GET {path}: HTTP {status}");
            }
            res.json::<serde_json::Value>().await.with_context(|| format!("GET {path}: not JSON"))
        }
    };
    let me = get("/api/users/me".into()).await?;
    if me["Role"] != 1 {
        bail!("the API key must belong to an administrator of the source");
    }
    let me_id = me["Id"].as_i64().context("GET /api/users/me: no Id")?;
    let status = get("/api/status".into()).await?;
    let mut snap = ApiSnapshot {
        version: status["Version"].as_str().unwrap_or_default().to_owned(),
        instance_id: status["InstanceID"].as_str().map(str::to_owned),
        ..Default::default()
    };
    for (bucket, path) in API_BUCKETS {
        let v = get(path.into()).await?;
        let items = v.as_array().cloned().with_context(|| format!("GET {path}: not a list"))?;
        snap.buckets.insert(bucket.into(), items);
    }
    let stacks: Vec<(i64, i64)> =
        snap.buckets["stacks"].iter().filter_map(|s| Some((s["Id"].as_i64()?, s["Type"].as_i64()?))).collect();
    for (id, kind) in stacks {
        if kind == 1 {
            continue; // Swarm stacks are skipped by the import
        }
        let f = get(format!("/api/stacks/{id}/file")).await?;
        if let Some(c) = f["StackFileContent"].as_str() {
            snap.stack_files.insert(id, c.to_owned());
        }
    }
    Ok((snap, me_id))
}

/// Runs the API import if this database is still empty (see `run`).
pub async fn run_api(
    store: &Store,
    secrets: &SecretBox,
    data: &Path,
    config: &crate::config::Config,
    url: &str,
) -> anyhow::Result<Option<Report>> {
    if let Some(from) = store.setting::<String>(MARKER).await? {
        tracing::info!(%from, "data already imported; skipping --import-from-url");
        return Ok(None);
    }
    if store.count_users().await? > 0 {
        bail!("--import-from-url needs an empty container-crane database, but this one already has users");
    }
    let key_path = config.import_api_key_file.as_deref().context("--import-api-key-file is required")?;
    let key = std::fs::read_to_string(key_path).with_context(|| format!("reading {}", key_path.display()))?;
    let pw_path = config.admin_password_file.as_deref().context("--admin-password-file is required")?;
    let pw = std::fs::read_to_string(pw_path).with_context(|| format!("reading {}", pw_path.display()))?;
    let (snap, me) = snapshot(url, key.trim(), config.import_tls_skip_verify).await?;
    let plan = snap.plan()?;
    let mut report = apply(store, secrets, data, None, plan).await?;
    let hash = crane_auth::password::hash(pw.trim_end_matches(['\n', '\r']))?;
    store.set_password_hash(me, &hash).await.context("setting the administrator password")?;
    report.source = url.to_owned();
    finish(store, data, report).await
}

/// Writes an imported stack's entry file under `<data>/compose/<id>/`.
fn write_entry(data: &Path, id: i64, entry: &str, content: &str) -> anyhow::Result<()> {
    let rel = Path::new(entry);
    if rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        bail!("entry point {entry:?} is not a relative path");
    }
    let path = data.join("compose").join(id.to_string()).join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    Ok(())
}

async fn apply(
    store: &Store,
    secrets: &SecretBox,
    data: &Path,
    dir: Option<&Path>,
    plan: Plan,
) -> anyhow::Result<Report> {
    let mut r =
        Report { schema_version: plan.schema_version.clone(), warnings: plan.warnings.clone(), ..Default::default() };
    if let Some(id) = &plan.instance_id {
        store.set_setting("instance_id", id).await?;
    }
    // Keep the agent key so agents that pinned the old server keep trusting us.
    let has_agents = plan
        .environments
        .iter()
        .any(|e| matches!(e.kind, EnvironmentKind::DockerAgent | EnvironmentKind::KubernetesAgent));
    let Some(dir) = dir else {
        if has_agents {
            r.warnings.push(
                "agent environments: the source's agent key is not available through the API; set --agent-secret \
                 to the agents' AGENT_SECRET or re-associate them"
                    .into(),
            );
        }
        return apply_records(store, secrets, data, None, plan, r).await;
    };
    match std::fs::read_to_string(dir.join("portainer.key")) {
        Ok(pem) => match crane_docker::agent::AgentSigner::from_pem(&pem) {
            Ok(_) => crate::state::store_agent_key(store, secrets, &pem).await?,
            Err(e) => r.warnings.push(format!("portainer.key not usable ({e}): agents must be re-associated")),
        },
        Err(_) if has_agents => {
            r.warnings.push("no portainer.key: agent environments must be re-associated".into());
        }
        Err(_) => {}
    }
    apply_records(store, secrets, data, Some(dir), plan, r).await
}

async fn apply_records(
    store: &Store,
    secrets: &SecretBox,
    data: &Path,
    dir: Option<&Path>,
    plan: Plan,
    mut r: Report,
) -> anyhow::Result<Report> {
    for u in &plan.users {
        let role = if u.admin { GlobalRole::Admin } else { GlobalRole::User };
        store
            .create_user(NewUser {
                id: Some(u.id),
                username: u.username.clone(),
                password_hash: u.password_hash.clone(),
                role,
            })
            .await
            .with_context(|| format!("user {}", u.username))?;
        r.users += 1;
    }
    for (id, name) in &plan.teams {
        store.import_team(*id, name).await.with_context(|| format!("team {name}"))?;
        r.teams += 1;
    }
    for (team, user, leader) in &plan.memberships {
        if let Err(e) = store.add_team_member(*team, *user, *leader).await {
            r.warnings.push(format!("membership team {team} user {user}: {e}"));
        }
    }
    for (id, name) in &plan.tags {
        store.import_tag(*id, name).await.with_context(|| format!("tag {name}"))?;
        r.tags += 1;
    }
    for g in &plan.groups {
        store
            .import_group(g.id, &g.name, &g.description, &g.tag_ids)
            .await
            .with_context(|| format!("group {}", g.name))?;
        r.groups += 1;
    }
    for e in &plan.environments {
        let env = store
            .create_environment(NewEnvironment {
                id: Some(e.id),
                name: e.name.clone(),
                kind: e.kind,
                url: e.url.clone(),
                public_url: e.public_url.clone(),
                group_id: e.group_id,
                tag_ids: e.tag_ids.clone(),
            })
            .await
            .with_context(|| format!("environment {}", e.name))?;
        if let (Some(t), EnvironmentKind::Docker) = (&e.tls, e.kind) {
            let read = |p: &Option<String>| -> Option<String> {
                let path = source_path(dir?, p.as_deref()?);
                match std::fs::read_to_string(&path) {
                    Ok(s) => Some(s),
                    Err(err) => {
                        tracing::warn!(path = %path.display(), error = %err, "TLS file not readable");
                        None
                    }
                }
            };
            let m = TlsMaterial {
                ca_pem: read(&t.ca_path),
                cert_pem: read(&t.cert_path),
                key_pem: read(&t.key_path),
                skip_verify: t.skip_verify,
            };
            if (t.ca_path.is_some() && m.ca_pem.is_none()) || (t.cert_path.is_some() && m.cert_pem.is_none()) {
                r.warnings.push(format!("environment {} ({}): TLS files missing; fix its TLS settings", e.id, e.name));
            }
            let ct = secrets.encrypt(&serde_json::to_vec(&m)?)?;
            let sid = store.put_secret("docker_tls", &ct).await?;
            store.set_environment_config(env.id, &serde_json::json!({ "tls_secret": sid })).await?;
        }
        r.environments += 1;
    }
    for b in &plan.bindings {
        match store.put_role_binding(*b).await {
            Ok(_) => r.role_bindings += 1,
            Err(e) => r.warnings.push(format!("role binding {b:?}: {e}")),
        }
    }
    for k in &plan.api_keys {
        match store.import_api_key(k.user_id, &k.description, &k.prefix, &k.digest, k.created_at, k.last_used).await {
            Ok(()) => r.api_keys += 1,
            Err(e) => r.warnings.push(format!("API key {} of user {}: {e}", k.prefix, k.user_id)),
        }
    }
    for g in &plan.registries {
        let secret = match &g.password {
            Some(pw) => Some(store.put_secret("registry_password", &secrets.encrypt(pw.as_bytes())?).await?),
            None => None,
        };
        store
            .create_registry(crane_store::NewRegistry {
                id: Some(g.id),
                name: g.name.clone(),
                kind: g.kind,
                url: g.url.clone(),
                base_url: g.base_url.clone(),
                username: g.username.clone(),
                password_secret: secret,
            })
            .await
            .with_context(|| format!("registry {}", g.name))?;
        r.registries += 1;
        // Keep the source's rule: environments without a grant are administrators-only.
        for e in &plan.environments {
            let (users, teams, namespaces) = g.accesses.get(&e.id).cloned().unwrap_or_default();
            let a = crane_store::RegistryAccess { registry_id: g.id, environment_id: e.id, users, teams, namespaces };
            if let Err(err) = store.set_registry_access(&a).await {
                r.warnings.push(format!("registry {} access on environment {}: {err}", g.name, e.id));
            }
        }
    }
    for c in &plan.resource_controls {
        match store.create_resource_control(c).await {
            Ok(_) => r.resource_controls += 1,
            Err(e) => r.warnings.push(format!("resource control {} (type {}): {e}", c.resource_id, c.resource_type)),
        }
    }
    for s in &plan.stacks {
        if !plan.environments.iter().any(|e| e.id == s.environment_id) {
            r.warnings.push(format!("stack {} ({}): its environment was not imported, skipped", s.id, s.name));
            continue;
        }
        let rec = store
            .create_stack(NewStack {
                id: Some(s.id),
                name: s.name.to_lowercase(),
                stack_type: s.stack_type,
                environment_id: s.environment_id,
                entry_point: s.entry_point.clone(),
                env: s.env.iter().map(|(n, v)| EnvVar { name: n.clone(), value: v.clone() }).collect(),
                namespace: s.namespace.clone(),
                swarm_id: s.swarm_id.clone(),
                created_by: s.created_by.clone(),
            })
            .await
            .with_context(|| format!("stack {}", s.name))?;
        store.set_stack_origin(rec.id, &s.created_by, s.created_at).await?;
        store.set_stack_status(rec.id, 1, "").await?;
        if let Some(content) = &s.content {
            if let Err(e) = write_entry(data, rec.id, &s.entry_point, content) {
                r.warnings.push(format!("stack {} ({}): file not written: {e}", s.id, s.name));
            }
        } else if let Some(dir) = dir {
            let from = source_path(dir, &s.project_path);
            let to = data.join("compose").join(rec.id.to_string());
            if let Err(e) = copy_dir(&from, &to) {
                r.warnings.push(format!("stack {} ({}): files not copied from {}: {e}", s.id, s.name, from.display()));
            }
        } else {
            r.warnings.push(format!("stack {} ({}): no file content available", s.id, s.name));
        }
        r.stacks += 1;
    }
    if let Some(l) = &plan.ldap {
        import_ldap(store, secrets, dir, l, &mut r).await?;
    }
    Ok(r)
}

/// Stores the source's LDAP settings (reader password encrypted) and, when LDAP was
/// the active method and the settings are usable, makes it the active method here too.
async fn import_ldap(
    store: &Store,
    secrets: &SecretBox,
    dir: Option<&Path>,
    l: &crane_migrate::portainer::PlanLdap,
    r: &mut Report,
) -> anyhow::Result<()> {
    use crate::api::ldap::{LDAP_SETTINGS, SECRET_PURPOSE, StoredLdap, StoredSearch, normalize_url};
    let ca_pem = match (&l.ca_path, dir) {
        (None, _) => String::new(),
        (Some(p), Some(dir)) => match std::fs::read_to_string(source_path(dir, p)) {
            Ok(pem) if pem.contains("-----BEGIN CERTIFICATE-----") => pem.trim().to_owned(),
            _ => {
                r.warnings.push(format!("LDAP CA certificate {p} not readable: add it in the LDAP settings"));
                String::new()
            }
        },
        (Some(p), None) => {
            r.warnings
                .push(format!("LDAP CA certificate {p} is not available through the API: add it in the LDAP settings"));
            String::new()
        }
    };
    let password_secret = match &l.password {
        Some(pw) if !l.anonymous_mode => {
            Some(store.put_secret(SECRET_PURPOSE, &secrets.encrypt(pw.as_bytes())?).await?)
        }
        _ => None,
    };
    let search = |s: &crane_migrate::portainer::PlanLdapSearch| StoredSearch {
        base_dn: s.base_dn.clone(),
        filter: s.filter.clone(),
        attribute: s.attribute.clone(),
    };
    let stored = StoredLdap {
        urls: l.urls.iter().map(|u| normalize_url(u, l.tls)).collect(),
        start_tls: l.start_tls,
        tls_skip_verify: l.tls_skip_verify,
        ca_pem,
        anonymous_mode: l.anonymous_mode,
        reader_dn: l.reader_dn.clone(),
        password_secret,
        user_search: l.user_search.iter().map(search).collect(),
        group_search: l.group_search.iter().map(search).collect(),
        auto_create_users: l.auto_create_users,
    };
    store.set_setting(LDAP_SETTINGS, &stored).await?;
    r.ldap = true;
    if !l.enabled {
        return Ok(());
    }
    let usable = !stored.user_search.is_empty() && (stored.anonymous_mode || stored.password_secret.is_some());
    if !usable {
        r.warnings.push(
            "LDAP was the sign-in method but its settings are incomplete here (no user search or no reader \
             password): internal sign-in stays active until they are completed"
                .into(),
        );
        return Ok(());
    }
    let mut rt: crate::state::RuntimeSettings =
        store.setting(crate::state::RUNTIME_SETTINGS).await.ok().flatten().unwrap_or_default();
    rt.authentication_method = Some(crate::api::ldap::METHOD_LDAP);
    store.set_setting(crate::state::RUNTIME_SETTINGS, &rt).await?;
    r.warnings.push(
        "LDAP sign-in is active, as in the source: administrators with a local password still sign in locally".into(),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_paths_map_into_the_source_dir() {
        let d = Path::new("/import");
        assert_eq!(source_path(d, "/data/tls/3/ca.pem"), Path::new("/import/tls/3/ca.pem"));
        assert_eq!(source_path(d, "/data/compose/1"), Path::new("/import/compose/1"));
        assert_eq!(source_path(d, "compose/1"), Path::new("/import/compose/1"));
    }
}
