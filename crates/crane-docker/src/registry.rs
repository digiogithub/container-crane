//! Registry credentials: which registry an image comes from, the `X-Registry-Auth`
//! header for engine pulls and the `config.json` the docker CLI reads.

use base64::Engine as _;
use serde_json::json;

/// Credentials for one registry server.
#[derive(Clone, PartialEq, Eq)]
pub struct RegistryAuth {
    /// Host (and optional port/path) as configured, e.g. `ghcr.io`, `registry:5000`.
    pub server: String,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for RegistryAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegistryAuth").field("server", &self.server).field("username", &self.username).finish()
    }
}

pub const DOCKER_HUB: &str = "docker.io";

/// Normalised registry host of a configured URL (`https://ghcr.io/` → `ghcr.io`;
/// Docker Hub aliases → `docker.io`).
pub fn normalise_server(url: &str) -> String {
    let lower = url.trim().to_ascii_lowercase();
    let s = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")).unwrap_or(&lower);
    let host = s.split('/').next().unwrap_or("").to_owned();
    match host.as_str() {
        "" | "index.docker.io" | "registry-1.docker.io" | "registry.hub.docker.com" | "hub.docker.com" => {
            DOCKER_HUB.into()
        }
        _ => host,
    }
}

/// Registry host of an image reference (`nginx` → `docker.io`,
/// `ghcr.io/org/app:1` → `ghcr.io`, `localhost:5000/x` → `localhost:5000`).
pub fn image_registry(image: &str) -> String {
    match image.split_once('/') {
        Some((first, _)) if first.contains('.') || first.contains(':') || first == "localhost" => {
            normalise_server(first)
        }
        _ => DOCKER_HUB.into(),
    }
}

/// Credentials matching `image` among `auths` (first match wins).
pub fn find_for_image<'a>(auths: &'a [RegistryAuth], image: &str) -> Option<&'a RegistryAuth> {
    let host = image_registry(image);
    auths.iter().find(|a| normalise_server(&a.server) == host)
}

/// `X-Registry-Auth` value: base64url JSON as the Engine API documents.
pub fn x_registry_auth(a: &RegistryAuth) -> String {
    let server = normalise_server(&a.server);
    let server = if server == DOCKER_HUB { "https://index.docker.io/v1/".to_owned() } else { server };
    let body = json!({"username": a.username, "password": a.password, "serveraddress": server});
    base64::engine::general_purpose::URL_SAFE.encode(body.to_string())
}

/// `X-Registry-Config` for `POST /build`: base64url JSON map of registry → credentials,
/// so private base images can be pulled.
pub fn x_registry_config(auths: &[RegistryAuth]) -> String {
    let mut map = serde_json::Map::new();
    for a in auths {
        let server = normalise_server(&a.server);
        let server = if server == DOCKER_HUB { "https://index.docker.io/v1/".to_owned() } else { server };
        map.entry(server.clone())
            .or_insert_with(|| json!({"username": a.username, "password": a.password, "serveraddress": server}));
    }
    base64::engine::general_purpose::URL_SAFE.encode(serde_json::Value::Object(map).to_string())
}

/// Upstream clients send `X-Registry-Auth: base64({"registryId": N})` to mean "use the
/// stored credentials of registry N". Returns N when the header has that shape.
pub fn registry_id_reference(header: &str) -> Option<i64> {
    let raw = base64::engine::general_purpose::URL_SAFE
        .decode(header.trim())
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(header.trim()))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(header.trim()))
        .ok()?;
    let v: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    v.get("registryId").or_else(|| v.get("RegistryID")).and_then(serde_json::Value::as_i64)
}

/// Docker CLI `config.json` with `auths` for every credential.
pub fn docker_config(auths: &[RegistryAuth]) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for a in auths {
        let server = normalise_server(&a.server);
        let key = if server == DOCKER_HUB { "https://index.docker.io/v1/".to_owned() } else { server };
        let token = base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", a.username, a.password));
        map.insert(key, json!({ "auth": token }));
    }
    json!({ "auths": map })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth(server: &str) -> RegistryAuth {
        RegistryAuth { server: server.into(), username: "u".into(), password: "p:w".into() }
    }

    #[test]
    fn image_hosts() {
        assert_eq!(image_registry("nginx"), "docker.io");
        assert_eq!(image_registry("library/nginx:1"), "docker.io");
        assert_eq!(image_registry("ghcr.io/org/app:1"), "ghcr.io");
        assert_eq!(image_registry("localhost:5000/x"), "localhost:5000");
        assert_eq!(image_registry("registry.example.com/a/b@sha256:00"), "registry.example.com");
        assert_eq!(normalise_server("https://index.docker.io/v1/"), "docker.io");
        assert_eq!(normalise_server("HTTPS://GHCR.io/"), "ghcr.io");
    }

    #[test]
    fn finds_credentials() {
        let auths = [auth("https://ghcr.io"), auth("")];
        assert_eq!(find_for_image(&auths, "ghcr.io/x/y").unwrap().server, "https://ghcr.io");
        assert_eq!(find_for_image(&auths, "alpine").unwrap().server, "");
        assert!(find_for_image(&auths[..1], "quay.io/x").is_none());
    }

    #[test]
    fn header_and_config_shapes() {
        let h = x_registry_auth(&auth("ghcr.io"));
        let v: serde_json::Value =
            serde_json::from_slice(&base64::engine::general_purpose::URL_SAFE.decode(&h).unwrap()).unwrap();
        assert_eq!(v, json!({"username": "u", "password": "p:w", "serveraddress": "ghcr.io"}));
        let c = docker_config(&[auth("ghcr.io"), auth("docker.io")]);
        assert_eq!(c["auths"]["ghcr.io"]["auth"], "dTpwOnc=");
        assert!(c["auths"]["https://index.docker.io/v1/"].is_object());
        let r = base64::engine::general_purpose::STANDARD.encode(r#"{"registryId":3}"#);
        assert_eq!(registry_id_reference(&r), Some(3));
        assert_eq!(registry_id_reference(&h), None);
        assert_eq!(registry_id_reference("e30="), None);
    }
}
