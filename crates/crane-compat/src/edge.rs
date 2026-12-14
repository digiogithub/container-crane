//! Edge agent polling (`GET /api/endpoints/{id}/edge/status`), lowercase JSON as the
//! agent reads it.

use serde::{Deserialize, Serialize};

/// Tunnel state told to the agent in [`PollStatus::status`].
pub mod tunnel_status {
    /// No tunnel wanted: the agent closes an open one.
    pub const IDLE: &str = "IDLE";
    /// The server wants a tunnel: the agent opens one with the sealed credentials.
    pub const REQUIRED: &str = "REQUIRED";
    /// The tunnel is up.
    pub const ACTIVE: &str = "ACTIVE";
}

/// Answer to an edge agent's poll.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PollStatus {
    pub status: String,
    /// Port named in the agent's reverse remote (`R:<port>:<agent api>`).
    pub port: u16,
    /// Edge jobs (none here).
    pub schedules: Vec<serde_json::Value>,
    /// Seconds until the next poll.
    pub checkin: f64,
    /// Sealed `user:password` for the tunnel (empty unless `REQUIRED`).
    pub credentials: String,
    /// Edge stacks (none here).
    pub stacks: Vec<serde_json::Value>,
    pub edge_configurations: serde_json::Map<String, serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialises_with_the_agent_field_names() {
        let p = PollStatus {
            status: tunnel_status::REQUIRED.into(),
            port: 49152,
            schedules: vec![],
            checkin: 5.0,
            credentials: "x".into(),
            stacks: vec![],
            edge_configurations: Default::default(),
        };
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["status"], "REQUIRED");
        assert_eq!(v["port"], 49152);
        assert_eq!(v["checkin"], 5.0);
        assert_eq!(v["credentials"], "x");
        assert!(v["schedules"].as_array().unwrap().is_empty() && v["stacks"].as_array().unwrap().is_empty());
        assert!(v["edge_configurations"].is_object());
    }
}

/// Async edge agents (`POST /api/endpoints/edge/async`): the agent pushes snapshots
/// and pulls queued commands instead of being reached through a tunnel. camelCase as
/// the agent writes and reads it (note `endpointId` in, `endpointID` out).
pub mod async_mode {
    use serde::{Deserialize, Serialize};
    use serde_json::Value;
    use serde_json::value::RawValue;

    /// What the agent sends.
    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Request {
        /// Absent while an agent started with a global key has no environment yet.
        pub endpoint_id: Option<i64>,
        /// Timestamp of the last command it ran (RFC 3339); present on command polls.
        pub command_timestamp: Option<String>,
        pub snapshot: Option<Snapshot>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Snapshot {
        /// Full Docker snapshot, kept raw: its exact bytes are the baseline the agent's
        /// later hashes refer to.
        pub docker: Option<Box<RawValue>>,
        /// RFC 6902 operations against the baseline.
        pub docker_patch: Option<Vec<Value>>,
        /// FNV-1a (32-bit) of the baseline the patch was computed against.
        pub docker_hash: Option<u32>,
        pub kubernetes: Option<Value>,
    }

    /// What the agent expects back (intervals in nanoseconds).
    #[derive(Debug, Clone, Serialize, PartialEq)]
    #[serde(rename_all = "camelCase")]
    pub struct Response {
        pub ping_interval: i64,
        pub snapshot_interval: i64,
        pub command_interval: i64,
        #[serde(rename = "endpointID")]
        pub endpoint_id: i64,
        pub commands: Vec<Command>,
        /// Asks for a full snapshot at once (the patch did not apply).
        pub need_full_snapshot: bool,
    }

    #[derive(Debug, Clone, Serialize, PartialEq)]
    pub struct Command {
        pub id: i64,
        /// `container`, `image`, `volume`, `normalStack`, ...
        #[serde(rename = "type")]
        pub kind: String,
        #[serde(rename = "endpointID")]
        pub endpoint_id: i64,
        /// RFC 3339; the agent sends back the timestamp of the last command it ran.
        pub timestamp: String,
        pub op: String,
        pub path: String,
        pub value: Value,
    }

    /// 32-bit FNV-1a, the agent's snapshot hash.
    pub fn fnv1a32(bytes: &[u8]) -> u32 {
        bytes.iter().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(*b)).wrapping_mul(0x0100_0193))
    }

    fn unescape(token: &str) -> String {
        token.replace("~1", "/").replace("~0", "~")
    }

    fn split(path: &str) -> Result<Vec<String>, String> {
        match path {
            "" => Ok(vec![]),
            p if p.starts_with('/') => Ok(p[1..].split('/').map(unescape).collect()),
            p => Err(format!("invalid pointer {p:?}")),
        }
    }

    fn index(token: &str, len: usize, append: bool) -> Result<usize, String> {
        if append && token == "-" {
            return Ok(len);
        }
        let i: usize = token.parse().map_err(|_| format!("invalid index {token:?}"))?;
        let max = if append { len } else { len.saturating_sub(1) };
        if (append && i <= len) || (!append && i < len) { Ok(i) } else { Err(format!("index {i} out of range {max}")) }
    }

    fn parent<'a>(doc: &'a mut Value, tokens: &[String]) -> Result<&'a mut Value, String> {
        let mut cur = doc;
        for t in tokens {
            cur = match cur {
                Value::Object(m) => m.get_mut(t).ok_or_else(|| format!("no member {t:?}"))?,
                Value::Array(a) => {
                    let i = index(t, a.len(), false)?;
                    &mut a[i]
                }
                _ => return Err(format!("{t:?} under a scalar")),
            };
        }
        Ok(cur)
    }

    fn take(doc: &mut Value, path: &str) -> Result<Value, String> {
        let tokens = split(path)?;
        let (last, init) = tokens.split_last().ok_or("cannot remove the root")?;
        match parent(doc, init)? {
            Value::Object(m) => m.remove(last).ok_or_else(|| format!("no member {last:?}")),
            Value::Array(a) => {
                let i = index(last, a.len(), false)?;
                Ok(a.remove(i))
            }
            _ => Err("remove under a scalar".into()),
        }
    }

    fn put(doc: &mut Value, path: &str, v: Value, replace: bool) -> Result<(), String> {
        let tokens = split(path)?;
        let Some((last, init)) = tokens.split_last() else {
            *doc = v;
            return Ok(());
        };
        match parent(doc, init)? {
            Value::Object(m) => {
                if replace && !m.contains_key(last) {
                    return Err(format!("no member {last:?}"));
                }
                m.insert(last.clone(), v);
            }
            Value::Array(a) if replace => {
                let i = index(last, a.len(), false)?;
                a[i] = v;
            }
            Value::Array(a) => {
                let i = index(last, a.len(), true)?;
                a.insert(i, v);
            }
            _ => return Err("member of a scalar".into()),
        }
        Ok(())
    }

    /// Applies RFC 6902 operations; on error `doc` may be partly changed.
    pub fn apply_patch(doc: &mut Value, ops: &[Value]) -> Result<(), String> {
        for op in ops {
            let path = op["path"].as_str().ok_or("operation without a path")?;
            let value = || op.get("value").cloned().ok_or_else(|| "operation without a value".to_owned());
            match op["op"].as_str().unwrap_or_default() {
                "add" => put(doc, path, value()?, false)?,
                "replace" => put(doc, path, value()?, true)?,
                "remove" => drop(take(doc, path)?),
                "move" => {
                    let from = op["from"].as_str().ok_or("move without from")?;
                    let v = take(doc, from)?;
                    put(doc, path, v, false)?;
                }
                "copy" => {
                    let from = op["from"].as_str().ok_or("copy without from")?;
                    let v = doc.pointer(from).cloned().ok_or_else(|| format!("no value at {from:?}"))?;
                    put(doc, path, v, false)?;
                }
                "test" => {
                    if doc.pointer(path) != Some(&value()?) {
                        return Err(format!("test failed at {path:?}"));
                    }
                }
                other => return Err(format!("unknown operation {other:?}")),
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use serde_json::json;

        #[test]
        fn fnv_matches_the_reference_vectors() {
            assert_eq!(fnv1a32(b""), 0x811c_9dc5);
            assert_eq!(fnv1a32(b"a"), 0xe40c_292c);
            assert_eq!(fnv1a32(b"foobar"), 0xbf9c_f968);
        }

        #[test]
        fn patches_apply() {
            let mut d = json!({"A": [{"S": "up"}, {"S": "down"}], "B": {"x~/y": 1}});
            let ops = json!([
                {"op": "replace", "path": "/A/1/S", "value": "up 2s"},
                {"op": "add", "path": "/A/-", "value": {"S": "new"}},
                {"op": "add", "path": "/A/0", "value": {"S": "first"}},
                {"op": "remove", "path": "/B/x~0~1y"},
                {"op": "add", "path": "/C", "value": 3},
                {"op": "move", "from": "/C", "path": "/D"},
                {"op": "copy", "from": "/D", "path": "/E"},
                {"op": "test", "path": "/E", "value": 3}
            ]);
            apply_patch(&mut d, ops.as_array().unwrap()).unwrap();
            assert_eq!(
                d,
                json!({"A": [{"S": "first"}, {"S": "up"}, {"S": "up 2s"}, {"S": "new"}], "B": {}, "D": 3, "E": 3})
            );
            for bad in [
                json!([{"op": "replace", "path": "/A/9/S", "value": 1}]),
                json!([{"op": "remove", "path": "/nope"}]),
                json!([{"op": "replace", "path": "/Z", "value": 1}]),
                json!([{"op": "test", "path": "/D", "value": 4}]),
                json!([{"op": "frobnicate", "path": "/D"}]),
            ] {
                assert!(apply_patch(&mut d.clone(), bad.as_array().unwrap()).is_err(), "{bad}");
            }
        }
    }
}
