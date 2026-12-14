//! Ingress controllers: which IngressClasses may be used, environment-wide and per
//! namespace.
//!
//! The policy lives in the environment's configuration JSON under [`POLICY_KEY`]:
//! `{"<class>": {"type": "nginx", "blocked": false, "blocked_namespaces": ["ns"]}}`.
//! A class missing from it is "new" and allowed. Blocking applies to users without
//! `environment.manage` when they write ingresses through the helper API.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crane_compat::kubernetes::{IngressController, IngressControllerWrite};
use crane_core::rbac::Permission;
use k8s_openapi::api::networking::v1::{Ingress, IngressClass};
use kube::Api;
use kube::api::ListParams;
use serde::{Deserialize, Serialize};

use super::{Ctx, flag, kube_err, parse_kube};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Key of the ingress class policy in the environment configuration.
const POLICY_KEY: &str = "kubernetes_ingress_classes";
/// Legacy annotation naming the class of an ingress.
const CLASS_ANNOTATION: &str = "kubernetes.io/ingress.class";

/// Stored policy of one class.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassPolicy {
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub blocked: bool,
    #[serde(default)]
    pub blocked_namespaces: BTreeSet<String>,
}

pub type Policy = BTreeMap<String, ClassPolicy>;

/// Controller type shown for a controller name.
pub fn controller_type(controller: &str) -> &'static str {
    let c = controller.to_ascii_lowercase();
    if c.contains("nginx") {
        "nginx"
    } else if c.contains("traefik") {
        "traefik"
    } else {
        "other"
    }
}

/// Whether `class` may be used in `ns` under `policy`.
pub fn allowed(policy: &Policy, class: &str, ns: &str) -> bool {
    policy.get(class).is_none_or(|p| !p.blocked && !p.blocked_namespaces.contains(ns))
}

/// The controller list: cluster classes (`(class, controller)`) merged with the stored
/// policy, plus custom classes only the policy knows. `ns` selects the namespace view.
pub fn merge(
    classes: &[(String, String)],
    policy: &Policy,
    used: &BTreeSet<String>,
    ns: Option<&str>,
) -> Vec<IngressController> {
    let entry = |class: &str, controller: &str, kind: &str| {
        let p = policy.get(class);
        let blocked = p.is_some_and(|p| p.blocked);
        let in_ns = ns.is_some_and(|n| p.is_some_and(|p| p.blocked_namespaces.contains(n)));
        IngressController {
            name: controller.to_owned(),
            class_name: class.to_owned(),
            kind: kind.to_owned(),
            availability: !blocked && !in_ns,
            new: p.is_none(),
            used: used.contains(class),
            blocked,
            blocked_namespaces: p.map(|p| p.blocked_namespaces.iter().cloned().collect()).unwrap_or_default(),
        }
    };
    let mut out: Vec<IngressController> = classes
        .iter()
        .map(|(class, controller)| {
            let kind = policy
                .get(class)
                .map(|p| p.kind.as_str())
                .filter(|k| !k.is_empty())
                .unwrap_or_else(|| controller_type(controller));
            entry(class, controller, kind)
        })
        .collect();
    for (class, p) in policy {
        if p.kind == "custom" && !classes.iter().any(|(c, _)| c == class) {
            out.push(entry(class, class, "custom"));
        }
    }
    out
}

/// Applies an environment-level update: `Availability` sets the class's global block.
pub fn update_environment(policy: &mut Policy, items: &[IngressControllerWrite]) {
    for i in items {
        let e = policy.entry(i.classname.clone()).or_default();
        e.blocked = !i.availability;
        if !i.kind.is_empty() {
            e.kind = i.kind.clone();
        }
    }
}

/// Applies a namespace-level update: `Availability` adds or removes `ns` from the
/// class's blocked namespaces; the global block is left alone.
pub fn update_namespace(policy: &mut Policy, items: &[IngressControllerWrite], ns: &str) {
    for i in items {
        let e = policy.entry(i.classname.clone()).or_default();
        if i.availability {
            e.blocked_namespaces.remove(ns);
        } else {
            e.blocked_namespaces.insert(ns.to_owned());
        }
        if e.kind.is_empty() && !i.kind.is_empty() {
            e.kind = i.kind.clone();
        }
    }
}

/// Reads the stored policy (an unreadable entry counts as absent).
pub async fn load_policy(state: &AppState, env: i64) -> ApiResult<Policy> {
    let c = state.store().environment_config(env).await?;
    Ok(c.get(POLICY_KEY).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default())
}

async fn save_policy(state: &AppState, env: i64, policy: &Policy) -> ApiResult<()> {
    let mut config = state.store().environment_config(env).await?;
    let obj = config.as_object_mut().ok_or_else(|| ApiError::internal("environment configuration is not an object"))?;
    obj.insert(POLICY_KEY.into(), serde_json::to_value(policy).map_err(ApiError::internal)?);
    state.store().set_environment_config(env, &config).await?;
    Ok(())
}

/// Refuses a blocked class to callers without `environment.manage`.
pub async fn check_class(state: &AppState, ctx: &Ctx, ns: &str, class: &str) -> ApiResult<()> {
    if class.is_empty() || ctx.acc.allows(Permission::EnvironmentManage) {
        return Ok(());
    }
    if allowed(&load_policy(state, ctx.env.id).await?, class, ns) {
        Ok(())
    } else {
        Err(ApiError::forbidden(format!("Ingress class {class} is not allowed in namespace {ns}")))
    }
}

fn class_of(i: &Ingress) -> Option<String> {
    i.spec
        .as_ref()
        .and_then(|s| s.ingress_class_name.clone())
        .or_else(|| i.metadata.annotations.as_ref().and_then(|a| a.get(CLASS_ANNOTATION)).cloned())
}

async fn controllers(
    state: &AppState,
    ctx: &Ctx,
    ns: Option<&str>,
    allowed_only: bool,
) -> ApiResult<Vec<IngressController>> {
    let classes: Vec<(String, String)> = Api::<IngressClass>::all(ctx.client.clone())
        .list(&ListParams::default())
        .await
        .map_err(kube_err)?
        .items
        .into_iter()
        .map(|c| (c.metadata.name.unwrap_or_default(), c.spec.and_then(|s| s.controller).unwrap_or_default()))
        .collect();
    let used: BTreeSet<String> =
        ctx.list::<Ingress>(ns, &ListParams::default()).await?.iter().filter_map(class_of).collect();
    let policy = load_policy(state, ctx.env.id).await?;
    let mut out = merge(&classes, &policy, &used, ns);
    if allowed_only {
        out.retain(|c| c.availability);
    }
    Ok(out)
}

fn parse_items(body: &[u8]) -> ApiResult<Vec<IngressControllerWrite>> {
    let items: Vec<IngressControllerWrite> = parse_kube(body)?;
    for i in &items {
        if !crane_kube::exec::valid_name(&i.classname, 253) {
            return Err(ApiError::bad_request(format!("Invalid ingress class name {:?}", i.classname)));
        }
    }
    Ok(items)
}

type Q = Query<BTreeMap<String, String>>;

/// `GET /api/kubernetes/{id}/ingresscontrollers` (`allowedOnly`).
pub async fn list(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Q,
) -> ApiResult<Json<Vec<IngressController>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(controllers(&state, &ctx, None, flag(&q, "allowedOnly")).await?))
}

/// `PUT /api/kubernetes/{id}/ingresscontrollers` with a list of
/// `{Name, ClassName, Type, Availability}`.
pub async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::EnvironmentManage).await?;
    ctx.cluster()?;
    let items = parse_items(&body)?;
    let mut policy = load_policy(&state, ctx.env.id).await?;
    update_environment(&mut policy, &items);
    save_policy(&state, ctx.env.id, &policy).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/ingresscontrollers` (`allowedOnly`).
pub async fn list_ns(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    Query(q): Q,
) -> ApiResult<Json<Vec<IngressController>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    Ok(Json(controllers(&state, &ctx, Some(&ns), flag(&q, "allowedOnly")).await?))
}

/// `PUT /api/kubernetes/{id}/namespaces/{ns}/ingresscontrollers`.
pub async fn update_ns(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::KubernetesNamespaceManage).await?;
    ctx.namespace(&ns)?;
    let items = parse_items(&body)?;
    let mut policy = load_policy(&state, ctx.env.id).await?;
    update_namespace(&mut policy, &items, &ns);
    save_policy(&state, ctx.env.id, &policy).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(class: &str, availability: bool) -> IngressControllerWrite {
        IngressControllerWrite { classname: class.into(), availability, ..Default::default() }
    }

    #[test]
    fn merge_and_updates() {
        let classes = vec![
            ("nginx".to_owned(), "k8s.io/ingress-nginx".to_owned()),
            ("traefik".to_owned(), "traefik.io/ingress-controller".to_owned()),
        ];
        let used: BTreeSet<String> = ["traefik".to_owned()].into();
        let mut policy = Policy::new();
        let l = merge(&classes, &policy, &used, None);
        assert_eq!(l.len(), 2);
        assert!(l.iter().all(|c| c.new && c.availability));
        assert_eq!(
            (l[0].kind.as_str(), l[0].name.as_str(), l[0].class_name.as_str()),
            ("nginx", "k8s.io/ingress-nginx", "nginx")
        );
        assert_eq!((l[1].kind.as_str(), l[1].used), ("traefik", true));

        update_environment(&mut policy, &[w("nginx", false), w("traefik", true)]);
        update_namespace(&mut policy, &[w("traefik", false)], "team-a");
        policy.insert("mine".into(), ClassPolicy { kind: "custom".into(), ..Default::default() });
        let l = merge(&classes, &policy, &used, None);
        assert_eq!(l.len(), 3);
        assert!(l.iter().all(|c| !c.new));
        assert!(!l[0].availability && l[0].blocked);
        assert!(l[1].availability, "namespace blocks do not show environment-wide");
        assert_eq!(l[1].blocked_namespaces, ["team-a"]);
        assert_eq!((l[2].class_name.as_str(), l[2].kind.as_str()), ("mine", "custom"));
        let in_a = merge(&classes, &policy, &used, Some("team-a"));
        assert!(!in_a[1].availability);
        assert!(merge(&classes, &policy, &used, Some("team-b"))[1].availability);

        assert!(!allowed(&policy, "nginx", "x"));
        assert!(!allowed(&policy, "traefik", "team-a"));
        assert!(allowed(&policy, "traefik", "team-b"));
        assert!(allowed(&policy, "unknown", "team-a"));
        update_namespace(&mut policy, &[w("traefik", true)], "team-a");
        assert!(allowed(&policy, "traefik", "team-a"));
        assert!(policy["nginx"].blocked, "namespace updates keep the global block");
        assert_eq!(controller_type("haproxy.org/ingress"), "other");
    }
}
