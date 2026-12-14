//! `POST /api/kubernetes/{id}/manifests/dry_run`: validates a multi-document manifest
//! with a server-side apply in `dryRun=All` mode, object by object.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use crane_compat::kubernetes::{DryRunObject, DryRunResult, ManifestDryRun};
use crane_core::rbac::Permission;
use crane_kube::apply::{self, ManifestObject};

use super::{Ctx, parse_kube};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Largest manifest accepted.
const MAX_MANIFEST: usize = 5 << 20;

/// Namespace access of one object: `ns` is `None` for cluster-scoped objects.
fn access_error(ctx: &Ctx, o: &ManifestObject, ns: Option<&str>) -> Option<String> {
    match ns {
        None if ctx.allowed.is_some() => Some(format!(
            "{} {} is cluster-scoped; only environment administrators may deploy it",
            o.target.kind, o.target.name
        )),
        Some(n) if !ctx.sees(n) => Some(format!("No access to namespace {n}")),
        _ => None,
    }
}

async fn check(ctx: &Ctx, o: &ManifestObject, default_ns: &str) -> DryRunObject {
    let mut r = DryRunObject {
        api_version: o.target.api_version.clone(),
        kind: o.target.kind.clone(),
        name: o.target.name.clone(),
        namespace: o.target.namespace.clone().unwrap_or_default(),
        valid: false,
        error: None,
    };
    let (ar, ns) = match apply::resolve_one(&ctx.client, o, default_ns).await {
        Ok(x) => x,
        Err(e) => {
            r.error = Some(e.to_string());
            return r;
        }
    };
    r.namespace = ns.clone().unwrap_or_default();
    if let Some(e) = access_error(ctx, o, ns.as_deref()) {
        r.error = Some(e);
        return r;
    }
    match apply::dry_run(&ctx.client, o, &ar, ns.as_deref()).await {
        Ok(()) => r.valid = true,
        Err(e) => r.error = Some(e.to_string()),
    }
    r
}

/// `POST /api/kubernetes/{id}/manifests/dry_run` `{"manifest": "<yaml>", "namespace": "..."}`:
/// 400 when the YAML cannot be parsed, else per-object results (`valid` is true when
/// every object passed).
pub async fn dry_run(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<DryRunResult>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    let p: ManifestDryRun = parse_kube(&body)?;
    if p.manifest.len() > MAX_MANIFEST {
        return Err(ApiError::bad_request("The manifest is too large"));
    }
    let ns = p.namespace.filter(|n| !n.is_empty()).unwrap_or_else(|| "default".into());
    ctx.namespace(&ns)?;
    let objects = apply::parse(&p.manifest).map_err(|e| ApiError::bad_request(format!("Invalid manifest: {e}")))?;
    let mut results = Vec::with_capacity(objects.len());
    for o in &objects {
        results.push(check(&ctx, o, &ns).await);
    }
    Ok(Json(DryRunResult { valid: results.iter().all(|r| r.valid), results }))
}
