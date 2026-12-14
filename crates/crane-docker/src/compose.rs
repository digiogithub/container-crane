//! Runs `docker compose` for stacks (ADR 0012).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::engine::EngineAddr;

/// Maximum captured output per command.
const MAX_OUTPUT: usize = 256 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ComposeError {
    #[error("cannot run {0}: {1}")]
    Spawn(String, std::io::Error),
    #[error("compose timed out after {0:?}")]
    Timeout(Duration),
    #[error("compose failed (exit {code:?}): {output}")]
    Failed { code: Option<i32>, output: String },
    #[error("invalid stack name")]
    Name,
}

/// What to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// `up -d --remove-orphans` (optionally pulling images first).
    Up { pull: bool },
    /// `stop`
    Stop,
    /// `down --remove-orphans`
    Down,
}

/// Compose project names: lowercase alphanumerics, `-` and `_`, starting with a letter
/// or digit (the compose specification's rule).
pub fn project_name(name: &str) -> Result<String, ComposeError> {
    let n = name.to_lowercase();
    let ok = !n.is_empty()
        && n.len() <= 63
        && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok { Ok(n) } else { Err(ComposeError::Name) }
}

/// Runner bound to a `docker` binary.
#[derive(Debug, Clone)]
pub struct Compose {
    pub docker_bin: PathBuf,
    pub timeout: Duration,
}

impl Compose {
    /// Builds the argument list (exposed for tests).
    pub fn args(project: &str, file: &Path, env_file: Option<&Path>, action: Action) -> Vec<String> {
        let mut a = vec!["compose".into(), "-p".into(), project.into(), "-f".into(), file.display().to_string()];
        if let Some(e) = env_file {
            a.push("--env-file".into());
            a.push(e.display().to_string());
        }
        match action {
            Action::Up { pull } => {
                a.extend(["up".into(), "-d".into(), "--remove-orphans".into()]);
                if pull {
                    a.extend(["--pull".into(), "always".into()]);
                }
            }
            Action::Stop => a.push("stop".into()),
            Action::Down => a.extend(["down".into(), "--remove-orphans".into()]),
        }
        a
    }

    /// Runs compose in `workdir` against `engine`. Returns combined output on success.
    pub async fn run(
        &self,
        engine: &EngineAddr,
        workdir: &Path,
        project: &str,
        file: &Path,
        env_file: Option<&Path>,
        action: Action,
    ) -> Result<String, ComposeError> {
        let host = match engine {
            EngineAddr::Unix(p) => format!("unix://{}", p.display()),
            EngineAddr::Tcp { host, port } => format!("tcp://{host}:{port}"),
        };
        let mut cmd = Command::new(&self.docker_bin);
        cmd.args(Self::args(project, file, env_file, action))
            .current_dir(workdir)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", workdir)
            .env("DOCKER_HOST", host)
            .env("DOCKER_CONFIG", workdir.join(".docker"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| ComposeError::Spawn(self.docker_bin.display().to_string(), e))?;
        let mut out = child.stdout.take().expect("piped");
        let mut err = child.stderr.take().expect("piped");
        let run = async {
            let (mut a, b, status) = tokio::join!(read_capped(&mut out), read_capped(&mut err), child.wait());
            a.extend_from_slice(&b);
            (status, String::from_utf8_lossy(&a).into_owned())
        };
        let (status, output) =
            tokio::time::timeout(self.timeout, run).await.map_err(|_| ComposeError::Timeout(self.timeout))?;
        match status {
            Ok(s) if s.success() => Ok(output),
            Ok(s) => Err(ComposeError::Failed { code: s.code(), output }),
            Err(e) => Err(ComposeError::Spawn(self.docker_bin.display().to_string(), e)),
        }
    }
}

/// Reads a stream to the end (so the child never blocks on a full pipe), keeping at most
/// [`MAX_OUTPUT`] bytes.
async fn read_capped<R: tokio::io::AsyncRead + Unpin>(r: &mut R) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buf = [0u8; 8192];
    while let Ok(n) = r.read(&mut buf).await {
        if n == 0 {
            break;
        }
        let room = MAX_OUTPUT.saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..n.min(room)]);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_names() {
        assert_eq!(project_name("My-App_1").unwrap(), "my-app_1");
        assert!(project_name("").is_err());
        assert!(project_name("-x").is_err());
        assert!(project_name("a b").is_err());
        assert!(project_name("a;rm -rf").is_err());
    }

    #[test]
    fn args_per_action() {
        let f = Path::new("/data/compose/1/docker-compose.yml");
        let env = Path::new("/data/compose/1/stack.env");
        assert_eq!(
            Compose::args("web", f, Some(env), Action::Up { pull: true }).join(" "),
            "compose -p web -f /data/compose/1/docker-compose.yml --env-file /data/compose/1/stack.env up -d --remove-orphans --pull always"
        );
        assert_eq!(
            Compose::args("web", f, None, Action::Down).join(" "),
            "compose -p web -f /data/compose/1/docker-compose.yml down --remove-orphans"
        );
    }

    #[tokio::test]
    async fn reports_failures_with_output() {
        let c = Compose { docker_bin: "/bin/sh".into(), timeout: Duration::from_secs(5) };
        // `/bin/sh compose ...` fails: there is no script named "compose".
        let dir = std::env::temp_dir();
        let r = c.run(&EngineAddr::Unix("/x".into()), &dir, "p", Path::new("f.yml"), None, Action::Stop).await;
        assert!(matches!(r, Err(ComposeError::Failed { .. })));
    }
}
