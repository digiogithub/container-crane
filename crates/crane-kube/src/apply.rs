//! Manifest stacks: parse multi-document YAML and apply it with server-side apply
//! (field manager `container-crane`), or delete what a manifest created.

use kube::api::{Api, DeleteParams, DynamicObject, Patch, PatchParams};
use kube::core::GroupVersionKind;
use kube::discovery::{ApiCapabilities, ApiResource, Scope};
use serde::Deserialize;

/// Field manager recorded on applied fields.
pub const FIELD_MANAGER: &str = "container-crane";
/// Label added to every object of a stack.
pub const STACK_LABEL: &str = "crane.dev/stack";

#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    #[error("document {index}: {message}")]
    Invalid { index: usize, message: String },
    #[error("{kind} {name}: {message}")]
    Kube { kind: String, name: String, message: String },
}

/// One object of a manifest, as identified for apply and delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub api_version: String,
    pub kind: String,
    pub name: String,
    /// Namespace given in the manifest, if any.
    pub namespace: Option<String>,
}

/// Parsed object plus its identity.
#[derive(Debug, Clone)]
pub struct ManifestObject {
    pub target: Target,
    pub object: serde_json::Value,
}

/// Objects of one manifest document, or why the document was rejected.
pub type Document = Result<Vec<ManifestObject>, String>;

/// Splits multi-document YAML into its non-empty documents (numbered from 0, empty
/// documents not counted) and validates each on its own; `List` objects are expanded.
/// A YAML syntax error ends the stream: it is the last document returned.
pub fn parse_documents(yaml: &str) -> Vec<Document> {
    let mut out = Vec::new();
    for doc in serde_yaml_ng::Deserializer::from_str(yaml) {
        let value = match serde_json::Value::deserialize(doc) {
            Ok(v) => v,
            Err(e) => {
                out.push(Err(e.to_string()));
                break;
            }
        };
        if value.is_null() {
            continue;
        }
        out.push(objects_of(value));
    }
    out
}

fn objects_of(value: serde_json::Value) -> Document {
    let items = if value.get("kind").and_then(|k| k.as_str()).is_some_and(|k| k.ends_with("List")) {
        value.get("items").and_then(|i| i.as_array()).cloned().unwrap_or_default()
    } else {
        vec![value]
    };
    let mut out = Vec::with_capacity(items.len());
    for object in items {
        let s = |k: &str| object.get(k).and_then(|v| v.as_str()).map(str::to_owned);
        let meta = |k: &str| object.get("metadata").and_then(|m| m.get(k)).and_then(|v| v.as_str()).map(str::to_owned);
        let target = Target {
            api_version: s("apiVersion").ok_or("apiVersion is required")?,
            kind: s("kind").ok_or("kind is required")?,
            name: meta("name").ok_or("metadata.name is required")?,
            namespace: meta("namespace"),
        };
        out.push(ManifestObject { target, object });
    }
    Ok(out)
}

/// Splits and validates multi-document YAML. Empty documents are skipped; `List`
/// objects are expanded. The first rejected document fails the whole manifest.
pub fn parse(yaml: &str) -> Result<Vec<ManifestObject>, ApplyError> {
    let mut out = Vec::new();
    for (index, doc) in parse_documents(yaml).into_iter().enumerate() {
        out.extend(doc.map_err(|message| ApplyError::Invalid { index, message })?);
    }
    if out.is_empty() {
        return Err(ApplyError::Invalid { index: 0, message: "the manifest holds no object".into() });
    }
    Ok(out)
}

fn gvk(t: &Target) -> GroupVersionKind {
    let (group, version) = t.api_version.rsplit_once('/').unwrap_or(("", t.api_version.as_str()));
    GroupVersionKind::gvk(group, version, &t.kind)
}

fn kube_err(t: &Target, e: impl std::fmt::Display) -> ApplyError {
    ApplyError::Kube { kind: t.kind.clone(), name: t.name.clone(), message: e.to_string() }
}

/// Resolves each object's resource and scope, and the namespace it will land in.
pub async fn resolve(
    client: &kube::Client,
    objects: &[ManifestObject],
    default_namespace: &str,
) -> Result<Vec<(ApiResource, Option<String>)>, ApplyError> {
    let mut out = Vec::new();
    for o in objects {
        out.push(resolve_one(client, o, default_namespace).await?);
    }
    Ok(out)
}

/// Resolves one object's resource and scope, and the namespace it will land in.
pub async fn resolve_one(
    client: &kube::Client,
    o: &ManifestObject,
    default_namespace: &str,
) -> Result<(ApiResource, Option<String>), ApplyError> {
    let (ar, caps): (ApiResource, ApiCapabilities) =
        kube::discovery::pinned_kind(client, &gvk(&o.target)).await.map_err(|e| kube_err(&o.target, e))?;
    let ns = match caps.scope {
        Scope::Namespaced => Some(o.target.namespace.clone().unwrap_or_else(|| default_namespace.to_owned())),
        Scope::Cluster => None,
    };
    Ok((ar, ns))
}

/// The object as sent: namespace set, and the stack label when there is a stack.
fn prepared(o: &ManifestObject, ns: Option<&str>, stack: Option<&str>) -> serde_json::Value {
    let mut obj = o.object.clone();
    if let Some(meta) = obj.get_mut("metadata").and_then(|m| m.as_object_mut()) {
        if let Some(ns) = ns {
            meta.insert("namespace".into(), ns.into());
        }
        if let Some(stack) = stack {
            let labels = meta.entry("labels").or_insert_with(|| serde_json::json!({}));
            if let Some(l) = labels.as_object_mut() {
                l.insert(STACK_LABEL.into(), stack.into());
            }
        }
    }
    obj
}

fn api(client: &kube::Client, ar: &ApiResource, ns: Option<&str>) -> Api<DynamicObject> {
    match ns {
        Some(ns) => Api::namespaced_with(client.clone(), ns, ar),
        None => Api::all_with(client.clone(), ar),
    }
}

/// Applies every object (labelled with the stack name), in manifest order.
pub async fn apply(
    client: &kube::Client,
    objects: &[ManifestObject],
    resolved: &[(ApiResource, Option<String>)],
    stack: &str,
) -> Result<(), ApplyError> {
    let params = PatchParams::apply(FIELD_MANAGER).force();
    for (o, (ar, ns)) in objects.iter().zip(resolved) {
        let obj = prepared(o, ns.as_deref(), Some(stack));
        api(client, ar, ns.as_deref())
            .patch(&o.target.name, &params, &Patch::Apply(&obj))
            .await
            .map_err(|e| kube_err(&o.target, e))?;
    }
    Ok(())
}

/// Server-side applies one object with `dryRun=All`: the API server validates and
/// admits it (schema, defaults, admission webhooks) without persisting anything.
pub async fn dry_run(
    client: &kube::Client,
    o: &ManifestObject,
    ar: &ApiResource,
    ns: Option<&str>,
) -> Result<(), ApplyError> {
    let params = PatchParams::apply(FIELD_MANAGER).force().dry_run();
    let obj = prepared(o, ns, None);
    api(client, ar, ns)
        .patch(&o.target.name, &params, &Patch::Apply(&obj))
        .await
        .map_err(|e| kube_err(&o.target, e))?;
    Ok(())
}

/// Deletes the objects in reverse order; objects already gone are ignored.
pub async fn delete(
    client: &kube::Client,
    objects: &[ManifestObject],
    resolved: &[(ApiResource, Option<String>)],
) -> Result<(), ApplyError> {
    for (o, (ar, ns)) in objects.iter().zip(resolved).rev() {
        match api(client, ar, ns.as_deref()).delete(&o.target.name, &DeleteParams::background()).await {
            Ok(_) => {}
            Err(kube::Error::Api(s)) if s.code == 404 => {}
            Err(e) => return Err(kube_err(&o.target, e)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_document_manifests() {
        let y = "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: a\n---\n---\napiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: web\n  namespace: x\n";
        let objs = parse(y).unwrap();
        assert_eq!(objs.len(), 2);
        assert_eq!(
            objs[1].target,
            Target {
                api_version: "apps/v1".into(),
                kind: "Deployment".into(),
                name: "web".into(),
                namespace: Some("x".into())
            }
        );
        let g = gvk(&objs[1].target);
        assert_eq!((g.group.as_str(), g.version.as_str()), ("apps", "v1"));
        assert_eq!(gvk(&objs[0].target).group, "");
    }

    #[test]
    fn expands_lists_and_rejects_bad_documents() {
        let list = "apiVersion: v1\nkind: List\nitems:\n- apiVersion: v1\n  kind: Secret\n  metadata: {name: s}\n";
        assert_eq!(parse(list).unwrap()[0].target.kind, "Secret");
        assert!(matches!(parse("kind: ConfigMap\nmetadata: {name: a}\n"), Err(ApplyError::Invalid { .. })));
        assert!(matches!(parse("apiVersion: v1\nkind: ConfigMap\n"), Err(ApplyError::Invalid { .. })));
        assert!(matches!(parse("a: [unclosed"), Err(ApplyError::Invalid { .. })));
        assert!(parse("---\n").is_err());
        let docs = parse_documents(
            "---\napiVersion: v1\nkind: ConfigMap\nmetadata: {name: a}\n---\n---\nkind: X\n---\na: [x\n---\napiVersion: v1\n",
        );
        assert_eq!(docs.len(), 3, "empty documents are not counted and a syntax error ends the stream");
        assert_eq!(docs[0].as_ref().unwrap()[0].target.name, "a");
        assert!(docs[1].as_ref().unwrap_err().contains("apiVersion"));
        assert!(docs[2].is_err());
    }

    #[test]
    fn prepared_objects_get_namespace_and_optional_stack_label() {
        let o = &parse("apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: a\n").unwrap()[0];
        let dry = prepared(o, Some("ns"), None);
        assert_eq!(dry["metadata"]["namespace"], "ns");
        assert!(dry["metadata"].get("labels").is_none());
        let applied = prepared(o, None, Some("shop"));
        assert_eq!(applied["metadata"]["labels"][STACK_LABEL], "shop");
        assert!(applied["metadata"].get("namespace").is_none());
    }
}
