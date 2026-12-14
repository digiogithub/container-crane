//! Case-insensitive JSON input (ADR 0008).
//!
//! The reference server decodes JSON request bodies case-insensitively and real clients
//! depend on it (`stackFileContent`, `swarmID`, ...). Input DTOs therefore declare their
//! fields in lowercase (`#[serde(rename_all = "lowercase")]`) and bodies go through
//! [`parse`], which lowercases object keys before deserialising. Values under keys listed
//! in [`OPAQUE_KEYS`] (free-form maps such as labels) keep their keys untouched.

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// Keys whose object values are user data and must not be case-folded.
pub const OPAQUE_KEYS: &[&str] = &["labels", "annotations", "values", "options", "driveropts", "env", "variables"];

/// Parses a JSON body case-insensitively into `T`.
pub fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, serde_json::Error> {
    parse_with(body, &[])
}

/// Like [`parse`], with `extra` keys (lowercase) whose object values are also kept
/// untouched (for example `data` and `selector` of Kubernetes payloads).
pub fn parse_with<T: DeserializeOwned>(body: &[u8], extra: &[&str]) -> Result<T, serde_json::Error> {
    let v: Value = serde_json::from_slice(body)?;
    serde_json::from_value(fold(v, extra))
}

fn fold(v: Value, extra: &[&str]) -> Value {
    match v {
        Value::Object(m) => {
            let mut out = Map::with_capacity(m.len());
            for (k, v) in m {
                // Go clients send `null` for nil slices and maps and decode it as the
                // zero value: treat it as an absent key.
                if v.is_null() {
                    continue;
                }
                let lk = k.to_lowercase();
                let opaque = OPAQUE_KEYS.contains(&lk.as_str()) || extra.contains(&lk.as_str());
                let v = if opaque { v } else { fold(v, extra) };
                out.insert(lk, v);
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.into_iter().map(|v| fold(v, extra)).collect()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[test]
    fn nulls_are_absent() {
        #[derive(Deserialize)]
        struct T {
            #[serde(default)]
            teamleaders: Vec<i64>,
            name: String,
            #[serde(default)]
            labels: Option<Value>,
        }
        let t: T = parse(br#"{"Name": "ops", "TeamLeaders": null, "Labels": {"a": null}}"#).unwrap();
        assert!(t.teamleaders.is_empty() && t.name == "ops");
        assert_eq!(t.labels, Some(serde_json::json!({"a": null})), "opaque values keep their nulls");
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "lowercase")]
    struct StackCreate {
        name: String,
        stackfilecontent: String,
        #[serde(default)]
        swarmid: Option<String>,
        #[serde(default)]
        labels: std::collections::BTreeMap<String, String>,
    }

    #[test]
    fn any_casing_is_accepted() {
        for body in [
            r#"{"Name":"web","StackFileContent":"x","SwarmID":"s1"}"#,
            r#"{"name":"web","stackFileContent":"x","swarmID":"s1"}"#,
            r#"{"NAME":"web","STACKFILECONTENT":"x","swarmid":"s1"}"#,
        ] {
            let s: StackCreate = parse(body.as_bytes()).unwrap();
            assert_eq!(s.name, "web");
            assert_eq!(s.swarmid.as_deref(), Some("s1"));
        }
    }

    #[test]
    fn opaque_maps_keep_their_keys() {
        let s: StackCreate =
            parse(br#"{"name":"a","stackFileContent":"b","Labels":{"Com.Example.Owner":"Ana"}}"#).unwrap();
        assert_eq!(s.labels.get("Com.Example.Owner").map(String::as_str), Some("Ana"));
    }

    #[test]
    fn extra_opaque_keys() {
        #[derive(Deserialize)]
        struct W {
            data: std::collections::BTreeMap<String, String>,
        }
        let w: W = parse_with(br#"{"Data":{"Key.Upper":"v"}}"#, &["data"]).unwrap();
        assert!(w.data.contains_key("Key.Upper"));
        let w: W = parse(br#"{"Data":{"Key.Upper":"v"}}"#).unwrap();
        assert!(w.data.contains_key("key.upper"));
    }
}
