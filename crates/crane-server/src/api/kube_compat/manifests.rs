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

/// Dry-runs one object of document `index`. `explicit_ns` is the namespace the request
/// named: a namespaced object declaring another one is rejected.
async fn check(
    ctx: &Ctx,
    index: usize,
    o: &ManifestObject,
    default_ns: &str,
    explicit_ns: Option<&str>,
) -> DryRunObject {
    let mut r = DryRunObject {
        document_index: index,
        api_version: o.target.api_version.clone(),
        kind: o.target.kind.clone(),
        name: o.target.name.clone(),
        namespace: o.target.namespace.clone().unwrap_or_default(),
        ..Default::default()
    };
    let (ar, ns) = match apply::resolve_one(&ctx.client, o, default_ns).await {
        Ok(x) => x,
        Err(e) => {
            r.outcome(Some(e.to_string()));
            return r;
        }
    };
    r.namespace = ns.clone().unwrap_or_default();
    if let (Some(_), Some(declared), Some(wanted)) = (&ns, &o.target.namespace, explicit_ns)
        && declared != wanted
    {
        r.outcome(Some(format!("{} {} declares namespace {declared}, not {wanted}", o.target.kind, o.target.name)));
        return r;
    }
    if let Some(e) = access_error(ctx, o, ns.as_deref()) {
        r.outcome(Some(e));
        return r;
    }
    r.outcome(apply::dry_run(&ctx.client, o, &ar, ns.as_deref()).await.err().map(|e| e.to_string()));
    r
}

/// `POST /api/kubernetes/{id}/manifests/dry_run` with `{"manifests": ["<yaml>"], "namespace"}`
/// (or one `manifest`): per-object results, `documentIndex` counting the non-empty
/// documents of all manifests; a document rejected before its object could be named
/// (malformed YAML, no kind) is a result of its own. `valid` is true when every object
/// passed; 400 when there is no document at all. Nothing is persisted.
pub async fn dry_run(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<DryRunResult>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    let p: ManifestDryRun = parse_kube(&body)?;
    let mut manifests = p.manifests;
    if !p.manifest.is_empty() {
        manifests.push(p.manifest);
    }
    if manifests.iter().map(String::len).sum::<usize>() > MAX_MANIFEST {
        return Err(ApiError::bad_request("The manifest is too large"));
    }
    let explicit = p.namespace.filter(|n| !n.is_empty());
    let ns = explicit.clone().unwrap_or_else(|| "default".into());
    ctx.namespace(&ns)?;
    let docs: Vec<_> = manifests.iter().flat_map(|m| apply::parse_documents(m)).collect();
    if docs.is_empty() {
        return Err(ApiError::bad_request("The manifest holds no document"));
    }
    let mut results = Vec::with_capacity(docs.len());
    for (index, doc) in docs.iter().enumerate() {
        match doc {
            Ok(objects) => {
                for o in objects {
                    results.push(check(&ctx, index, o, &ns, explicit.as_deref()).await);
                }
            }
            Err(e) => {
                let mut r = DryRunObject { document_index: index, ..Default::default() };
                r.outcome(Some(format!("document {index}: {e}")));
                results.push(r);
            }
        }
    }
    Ok(Json(DryRunResult { valid: results.iter().all(|r| r.valid), results }))
}
