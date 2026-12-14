//! Kubernetes manifest helpers for the diff viewer (ADR 0004): YAML to JSON, removal of
//! server-managed noise, Secret masking and a line diff of the YAML renderings.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use similar::{Algorithm, DiffOp, capture_diff_slices, group_diff_ops};

/// Annotation kubectl writes on client-side apply (a copy of the whole object).
const LAST_APPLIED: &str = "kubectl.kubernetes.io/last-applied-configuration";
/// Metadata fields the server sets and that never reflect an edit.
const NOISY_METADATA: [&str; 6] =
    ["managedFields", "resourceVersion", "uid", "creationTimestamp", "generation", "selfLink"];
/// Placeholder of a masked Secret value.
pub const HIDDEN: &str = "(hidden)";
/// Placeholder of a masked Secret value that differs between the two sides.
pub const HIDDEN_CHANGED: &str = "(hidden, changed)";

/// Parses multi-document YAML into a JSON array of its documents (empty documents
/// skipped).
pub fn yaml_to_json(text: &str) -> Result<String, String> {
    let mut docs = Vec::new();
    for document in serde_yaml_ng::Deserializer::from_str(text) {
        let v = serde_json::Value::deserialize(document).map_err(|e| e.to_string())?;
        if !v.is_null() {
            docs.push(v);
        }
    }
    serde_json::to_string(&docs).map_err(|e| e.to_string())
}

/// Removes server-managed fields: `status`, `metadata.{managedFields, resourceVersion,
/// uid, creationTimestamp, generation, selfLink}` and the kubectl last-applied annotation.
pub fn normalize(v: &mut Value) {
    let Some(obj) = v.as_object_mut() else { return };
    obj.remove("status");
    let Some(meta) = obj.get_mut("metadata").and_then(Value::as_object_mut) else { return };
    for k in NOISY_METADATA {
        meta.remove(k);
    }
    let empty = match meta.get_mut("annotations").and_then(Value::as_object_mut) {
        Some(a) => {
            a.remove(LAST_APPLIED);
            a.is_empty()
        }
        None => false,
    };
    if empty {
        meta.remove("annotations");
    }
}

fn is_secret(v: Option<&Value>) -> bool {
    v.and_then(|v| v.get("kind")).and_then(Value::as_str) == Some("Secret")
}

/// Replaces Secret values (`data`, `stringData`) on both sides by a placeholder that
/// still tells whether the value changed.
pub fn mask_secrets(left: &mut Value, right: &mut Value) {
    if !is_secret(Some(left)) && !is_secret(Some(right)) {
        return;
    }
    for field in ["data", "stringData"] {
        let l: Map<String, Value> = left.get(field).and_then(Value::as_object).cloned().unwrap_or_default();
        let r: Map<String, Value> = right.get(field).and_then(Value::as_object).cloned().unwrap_or_default();
        if let Some(m) = left.get_mut(field).and_then(Value::as_object_mut) {
            for v in m.values_mut() {
                *v = HIDDEN.into();
            }
        }
        if let Some(m) = right.get_mut(field).and_then(Value::as_object_mut) {
            for (k, v) in m.iter_mut() {
                let changed = l.get(k) != r.get(k);
                *v = if changed && l.contains_key(k) { HIDDEN_CHANGED } else { HIDDEN }.into();
            }
        }
    }
}

/// Kind of a diff row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum RowKind {
    /// Unchanged line.
    #[serde(rename = "c")]
    Context,
    #[serde(rename = "a")]
    Added,
    #[serde(rename = "d")]
    Removed,
    /// Hunk header (`@@ -a,b +c,d @@`) standing for the lines left out.
    #[serde(rename = "h")]
    Hunk,
}

/// One line of the unified diff. Line numbers are 1-based; 0 means "not on that side".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    #[serde(rename = "k")]
    pub kind: RowKind,
    #[serde(rename = "o")]
    pub old: u32,
    #[serde(rename = "n")]
    pub new: u32,
    #[serde(rename = "s")]
    pub text: String,
}

/// A unified line diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LineDiff {
    pub rows: Vec<Row>,
    pub added: u32,
    pub removed: u32,
    #[serde(rename = "oldLines")]
    pub old_lines: u32,
    #[serde(rename = "newLines")]
    pub new_lines: u32,
}

fn lines(text: &str) -> Vec<&str> {
    if text.is_empty() { Vec::new() } else { text.strip_suffix('\n').unwrap_or(text).split('\n').collect() }
}

fn n(i: usize) -> u32 {
    u32::try_from(i + 1).unwrap_or(u32::MAX)
}

/// Line diff of `old` and `new`. `context` lines are kept around each change; `None`
/// keeps every line (no hunk headers).
pub fn diff_lines(old: &str, new: &str, context: Option<usize>) -> LineDiff {
    let a = lines(old);
    let b = lines(new);
    let ops = capture_diff_slices(Algorithm::Myers, &a, &b);
    let changed = ops.iter().any(|op| !matches!(op, DiffOp::Equal { .. }));
    let groups = match context {
        _ if !changed => Vec::new(),
        Some(c) => group_diff_ops(ops, c),
        None => vec![ops],
    };
    let mut out =
        LineDiff { rows: Vec::new(), added: 0, removed: 0, old_lines: a.len() as u32, new_lines: b.len() as u32 };
    for group in groups {
        if context.is_some() {
            let (Some(first), Some(last)) = (group.first(), group.last()) else { continue };
            let (o0, n0) = (first.old_range().start, first.new_range().start);
            let (o1, n1) = (last.old_range().end, last.new_range().end);
            out.rows.push(Row {
                kind: RowKind::Hunk,
                old: 0,
                new: 0,
                text: format!("@@ -{},{} +{},{} @@", o0 + 1, o1 - o0, n0 + 1, n1 - n0),
            });
        }
        for op in group {
            for i in op.old_range() {
                if matches!(op, DiffOp::Equal { .. }) {
                    let j = op.new_range().start + (i - op.old_range().start);
                    out.rows.push(Row { kind: RowKind::Context, old: n(i), new: n(j), text: a[i].to_owned() });
                } else {
                    out.removed += 1;
                    out.rows.push(Row { kind: RowKind::Removed, old: n(i), new: 0, text: a[i].to_owned() });
                }
            }
            if !matches!(op, DiffOp::Equal { .. }) {
                for j in op.new_range() {
                    out.added += 1;
                    out.rows.push(Row { kind: RowKind::Added, old: 0, new: n(j), text: b[j].to_owned() });
                }
            }
        }
    }
    out
}

/// Diff of two Kubernetes objects (`left` the live one, `right` the new one; JSON text,
/// `null` for a missing side): both are normalised, Secret values masked, rendered as
/// YAML (keys sorted) and diffed line by line.
pub fn diff_objects(left: &str, right: &str, context: Option<usize>) -> Result<LineDiff, String> {
    let mut l: Value = serde_json::from_str(left).map_err(|e| e.to_string())?;
    let mut r: Value = serde_json::from_str(right).map_err(|e| e.to_string())?;
    normalize(&mut l);
    normalize(&mut r);
    mask_secrets(&mut l, &mut r);
    let render = |v: &Value| -> Result<String, String> {
        if v.is_null() { Ok(String::new()) } else { serde_yaml_ng::to_string(v).map_err(|e| e.to_string()) }
    };
    Ok(diff_lines(&render(&l)?, &render(&r)?, context))
}

/// [`diff_objects`] serialised as JSON.
pub fn diff_objects_json(left: &str, right: &str, context: Option<usize>) -> Result<String, String> {
    serde_json::to_string(&diff_objects(left, right, context)?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn yaml_documents_to_json_array() {
        let j = yaml_to_json("a: 1\n---\n---\nkind: Pod\nmetadata:\n  name: x\n").expect("valid");
        let v: Value = serde_json::from_str(&j).expect("json");
        assert_eq!(v, json!([{"a": 1}, {"kind": "Pod", "metadata": {"name": "x"}}]));
        assert!(yaml_to_json("a: [1\n").is_err());
        assert_eq!(yaml_to_json("").expect("empty"), "[]");
    }

    #[test]
    fn normalize_strips_server_fields() {
        let mut v = json!({
            "kind": "Deployment",
            "metadata": {
                "name": "web", "uid": "u", "resourceVersion": "1", "generation": 3,
                "creationTimestamp": "t", "managedFields": [{}],
                "annotations": {LAST_APPLIED: "{}"}, "labels": {"a": "b"}
            },
            "spec": {"replicas": 2},
            "status": {"readyReplicas": 2}
        });
        normalize(&mut v);
        assert_eq!(
            v,
            json!({"kind": "Deployment", "metadata": {"name": "web", "labels": {"a": "b"}}, "spec": {"replicas": 2}})
        );
        let mut keep = json!({"metadata": {"annotations": {LAST_APPLIED: "{}", "x": "y"}}});
        normalize(&mut keep);
        assert_eq!(keep, json!({"metadata": {"annotations": {"x": "y"}}}));
    }

    #[test]
    fn secrets_are_masked_but_changes_show() {
        let mut l = json!({"kind": "Secret", "data": {"a": "MQ==", "b": "Mg=="}});
        let mut r = json!({"kind": "Secret", "data": {"a": "MQ==", "b": "Mw==", "c": "NA=="}});
        mask_secrets(&mut l, &mut r);
        assert_eq!(l["data"], json!({"a": HIDDEN, "b": HIDDEN}));
        assert_eq!(r["data"], json!({"a": HIDDEN, "b": HIDDEN_CHANGED, "c": HIDDEN}));
    }

    #[test]
    fn unified_rows_with_hunks() {
        let old = (1..=20).map(|i| format!("l{i}\n")).collect::<String>();
        let new = old.replace("l10\n", "x10\n");
        let d = diff_lines(&old, &new, Some(2));
        assert_eq!((d.added, d.removed), (1, 1));
        assert_eq!(d.rows[0].kind, RowKind::Hunk);
        assert_eq!(d.rows[0].text, "@@ -8,5 +8,5 @@");
        let kinds: Vec<RowKind> = d.rows.iter().map(|r| r.kind).collect();
        use RowKind::*;
        assert_eq!(kinds, vec![Hunk, Context, Context, Removed, Added, Context, Context]);
        assert_eq!((d.rows[3].old, d.rows[3].new), (10, 0));
        assert_eq!((d.rows[4].old, d.rows[4].new), (0, 10));
        let full = diff_lines(&old, &new, None);
        assert_eq!(full.rows.len(), 21);
        assert!(full.rows.iter().all(|r| r.kind != Hunk));
    }

    #[test]
    fn identical_texts_have_no_rows() {
        let d = diff_lines("a\nb\n", "a\nb\n", Some(3));
        assert!(d.rows.is_empty());
        assert_eq!((d.added, d.removed, d.old_lines), (0, 0, 2));
    }

    #[test]
    fn object_diff_ignores_noise_and_handles_new_objects() {
        let live = r#"{"kind":"ConfigMap","metadata":{"name":"c","uid":"1","resourceVersion":"9"},"data":{"k":"v"}}"#;
        let same = r#"{"kind":"ConfigMap","metadata":{"name":"c"},"data":{"k":"v"}}"#;
        assert!(diff_objects(live, same, Some(3)).expect("diff").rows.is_empty());
        let created = diff_objects("null", same, Some(3)).expect("diff");
        assert_eq!(created.removed, 0);
        assert_eq!(created.added, created.new_lines);
        let deleted = diff_objects(live, "null", None).expect("diff");
        assert_eq!(deleted.added, 0);
        assert!(deleted.removed > 0);
    }
}
