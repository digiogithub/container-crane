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
    let v: Value = serde_json::from_slice(body)?;
    serde_json::from_value(fold(v))
}

fn fold(v: Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut out = Map::with_capacity(m.len());
            for (k, v) in m {
                let lk = k.to_lowercase();
                let v = if OPAQUE_KEYS.contains(&lk.as_str()) { v } else { fold(v) };
                out.insert(lk, v);
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.into_iter().map(fold).collect()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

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
}
