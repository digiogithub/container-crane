//! Interactive `exec` into a pod container (TTY), for the websocket terminal.

use futures::SinkExt;
use futures::channel::mpsc;
use k8s_openapi::api::core::v1::Pod;
use kube::api::{Api, AttachParams, AttachedProcess, TerminalSize};
use tokio::io::{AsyncRead, AsyncWrite};

#[derive(Debug, thiserror::Error)]
pub enum ExecError {
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("exec failed: {0}")]
    Kube(String),
}

/// A running TTY exec.
pub struct PodExec {
    process: AttachedProcess,
    resize: Option<mpsc::Sender<TerminalSize>>,
}

impl std::fmt::Debug for PodExec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PodExec").finish_non_exhaustive()
    }
}

/// DNS-1123 label (namespaces, container names) or subdomain (pod names).
pub fn valid_name(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.')
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.ends_with(|c: char| c.is_ascii_alphanumeric())
}

impl PodExec {
    /// Starts `command` in `namespace/pod` (optionally a given container) with a TTY.
    pub async fn start(
        client: kube::Client,
        namespace: &str,
        pod: &str,
        container: Option<&str>,
        command: Vec<String>,
    ) -> Result<Self, ExecError> {
        if !valid_name(namespace, 63) {
            return Err(ExecError::Invalid("namespace"));
        }
        if !valid_name(pod, 253) {
            return Err(ExecError::Invalid("pod name"));
        }
        if container.is_some_and(|c| !valid_name(c, 63)) {
            return Err(ExecError::Invalid("container name"));
        }
        if command.is_empty() {
            return Err(ExecError::Invalid("command"));
        }
        let api: Api<Pod> = Api::namespaced(client, namespace);
        let mut params = AttachParams::interactive_tty();
        if let Some(c) = container {
            params = params.container(c);
        }
        let mut process = api.exec(pod, command, &params).await.map_err(|e| ExecError::Kube(e.to_string()))?;
        let resize = process.terminal_size();
        Ok(Self { process, resize })
    }

    /// Process stdin and stdout (stderr is merged into stdout by the TTY).
    pub fn io(
        &mut self,
    ) -> Option<(impl AsyncWrite + Unpin + Send + 'static, impl AsyncRead + Unpin + Send + 'static)> {
        Some((self.process.stdin()?, self.process.stdout()?))
    }

    /// Handle to resize the TTY from another task.
    pub fn resizer(&self) -> Resizer {
        Resizer(self.resize.clone())
    }

    /// Ends the session.
    pub fn abort(self) {
        self.process.abort();
    }
}

/// Clonable TTY resize handle.
#[derive(Clone)]
pub struct Resizer(Option<mpsc::Sender<TerminalSize>>);

impl std::fmt::Debug for Resizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Resizer")
    }
}

impl Resizer {
    pub async fn resize(&self, cols: u16, rows: u16) {
        if let Some(mut tx) = self.0.clone() {
            let _ = tx.send(TerminalSize { width: cols, height: rows }).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_name("web-7d9f.x", 253));
        assert!(!valid_name("Web", 63));
        assert!(!valid_name("-a", 63));
        assert!(!valid_name("a/b", 63));
        assert!(!valid_name("", 63));
    }
}
