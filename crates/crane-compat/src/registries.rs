//! `/api/registries` payloads.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Registry type codes of the compatible API.
pub mod registry_type {
    pub const QUAY: i64 = 1;
    pub const AZURE: i64 = 2;
    pub const CUSTOM: i64 = 3;
    pub const GITLAB: i64 = 4;
    pub const PROGET: i64 = 5;
    pub const DOCKER_HUB: i64 = 6;
    pub const ECR: i64 = 7;
    pub const GITHUB: i64 = 8;
}

/// Registry read model (the password is never returned).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct Registry {
    pub id: i64,
    #[serde(rename = "Type")]
    pub kind: i64,
    pub name: String,
    #[serde(rename = "URL")]
    pub url: String,
    #[serde(rename = "BaseURL")]
    pub base_url: String,
    pub authentication: bool,
    pub username: String,
    /// `{"<environment id>": {UserAccessPolicies, TeamAccessPolicies, Namespaces}}`
    /// (administrators only).
    pub registry_accesses: serde_json::Map<String, serde_json::Value>,
}

/// `POST /api/registries` and `PUT /api/registries/{id}` body (case-insensitive; on
/// update, absent fields keep their value and an empty password keeps the stored one).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct RegistryPayload {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<i64>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub baseurl: Option<String>,
    #[serde(default)]
    pub authentication: Option<bool>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

/// `POST /api/registries/{id}/configure` body (case-insensitive): the credentials and TLS
/// settings used to browse the registry. TLS files are PEM, sent as a base64 string (how
/// the reference's `[]byte` fields serialise), a PEM string or an array of bytes.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct RegistryConfigurePayload {
    pub authentication: bool,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    /// ECR region (stored; the region is otherwise read from the registry URL).
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub tls: bool,
    #[serde(default)]
    pub tlsskipverify: bool,
    #[serde(default, deserialize_with = "file_bytes")]
    pub tlscacertfile: Vec<u8>,
    #[serde(default, deserialize_with = "file_bytes")]
    pub tlscertfile: Vec<u8>,
    #[serde(default, deserialize_with = "file_bytes")]
    pub tlskeyfile: Vec<u8>,
}

fn file_bytes<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    use base64::Engine as _;
    use serde::de::Error;
    Ok(match Value::deserialize(d)? {
        Value::Null => Vec::new(),
        Value::String(s) if s.trim_start().starts_with("-----BEGIN") => s.into_bytes(),
        Value::String(s) => base64::engine::general_purpose::STANDARD
            .decode(s.trim())
            .map_err(|_| D::Error::custom("TLS files must be PEM, base64-encoded PEM or a byte array"))?,
        Value::Array(a) => a
            .iter()
            .map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok()))
            .collect::<Option<Vec<u8>>>()
            .ok_or_else(|| D::Error::custom("TLS file byte arrays hold numbers from 0 to 255"))?,
        _ => return Err(D::Error::custom("unexpected TLS file value")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn configure_payload_accepts_every_file_encoding() {
        use base64::Engine as _;
        let pem = "-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n";
        let b64 = base64::engine::general_purpose::STANDARD.encode(pem);
        let bytes: Vec<u8> = pem.bytes().collect();
        let body = json!({"Authentication": true, "Username": "u", "Password": "p", "TLS": true,
            "TLSSkipVerify": true, "TLSCACertFile": b64, "TLSCertFile": pem, "TLSKeyFile": bytes});
        let p: RegistryConfigurePayload = crate::input::parse(body.to_string().as_bytes()).unwrap();
        assert!(p.authentication && p.tls && p.tlsskipverify);
        assert_eq!((p.username.as_str(), p.password.as_str()), ("u", "p"));
        assert_eq!(p.tlscacertfile, pem.as_bytes());
        assert_eq!(p.tlscertfile, pem.as_bytes());
        assert_eq!(p.tlskeyfile, pem.as_bytes());
        let bad = json!({"Authentication": false, "TLSKeyFile": [1, 300]});
        assert!(crate::input::parse::<RegistryConfigurePayload>(bad.to_string().as_bytes()).is_err());
        assert!(crate::input::parse::<RegistryConfigurePayload>(b"{}").is_err(), "Authentication is required");
    }

    #[test]
    fn read_model_shape() {
        let r = Registry {
            id: 1,
            kind: 3,
            name: "r".into(),
            url: "r.example".into(),
            base_url: String::new(),
            authentication: true,
            username: "u".into(),
            registry_accesses: Default::default(),
        };
        assert_eq!(
            serde_json::to_value(&r).unwrap(),
            json!({"Id": 1, "Type": 3, "Name": "r", "URL": "r.example", "BaseURL": "", "Authentication": true, "Username": "u", "RegistryAccesses": {}})
        );
    }

    #[test]
    fn payload_is_case_insensitive() {
        let p: RegistryPayload =
            crate::input::parse(br#"{"Name":"r","Type":8,"URL":"ghcr.io","Authentication":true,"Password":"x"}"#)
                .unwrap();
        assert_eq!((p.kind, p.url.as_deref(), p.password.as_deref()), (Some(8), Some("ghcr.io"), Some("x")));
    }
}
