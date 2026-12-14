//! Runs `docker compose` for stacks (ADR 0012).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::engine::{EngineAddr, TlsMaterial};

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
    /// Swarm: `stack deploy --with-registry-auth` (`--prune` removes services no longer
    /// in the file; `pull` re-resolves image digests).
    SwarmDeploy { pull: bool, prune: bool },
    /// Swarm: `stack rm`.
    SwarmRemove,
}

impl Action {
    fn swarm(self) -> bool {
        matches!(self, Action::SwarmDeploy { .. } | Action::SwarmRemove)
    }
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

/// Secrets a compose run needs.
#[derive(Debug, Default, Clone, Copy)]
pub struct Credentials<'a> {
    pub tls: Option<&'a TlsMaterial>,
    pub registries: &'a [crate::registry::RegistryAuth],
}

/// Writes `dir/name` readable by the owner only.
fn write_private(dir: &Path, name: &str, content: &str) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(dir.join(name))?.write_all(content.as_bytes())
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
        match action {
            Action::SwarmDeploy { pull, prune } => {
                let mut a = vec!["stack".into(), "deploy".into(), "--compose-file".into(), file.display().to_string()];
                a.extend(["--with-registry-auth".into(), "--detach=true".into()]);
                if prune {
                    a.push("--prune".into());
                }
                a.extend(["--resolve-image".into(), if pull { "always" } else { "changed" }.into()]);
                a.push(project.into());
                return a;
            }
            Action::SwarmRemove => return vec!["stack".into(), "rm".into(), project.into()],
            _ => {}
        }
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
            Action::SwarmDeploy { .. } | Action::SwarmRemove => {}
        }
        a
    }

    /// Runs compose in `workdir` against `engine`. Returns combined output on success.
    /// TLS material (`<workdir>/.docker-tls`) and registry credentials
    /// (`<workdir>/.docker/config.json`) are written with mode 0600 for the duration of
    /// the command and removed afterwards.
    #[allow(clippy::too_many_arguments)]
    pub async fn run(
        &self,
        engine: &EngineAddr,
        creds: &Credentials<'_>,
        workdir: &Path,
        project: &str,
        file: &Path,
        env_file: Option<&Path>,
        action: Action,
    ) -> Result<String, ComposeError> {
        let tls = creds.tls;
        let tls_dir = workdir.join(".docker-tls");
        let config_dir = workdir.join(".docker");
        if let Some(m) = tls {
            write_tls(&tls_dir, m).map_err(|e| ComposeError::Spawn("TLS material".into(), e))?;
        }
        if !creds.registries.is_empty() {
            let json = crate::registry::docker_config(creds.registries).to_string();
            write_private(&config_dir, "config.json", &json)
                .map_err(|e| ComposeError::Spawn("registry credentials".into(), e))?;
        }
        let r = self.run_inner(engine, tls, &tls_dir, workdir, project, file, env_file, action).await;
        if tls.is_some() {
            let _ = std::fs::remove_dir_all(&tls_dir);
        }
        if !creds.registries.is_empty() {
            let _ = std::fs::remove_file(config_dir.join("config.json"));
        }
        r
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_inner(
        &self,
        engine: &EngineAddr,
        tls: Option<&TlsMaterial>,
        tls_dir: &Path,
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
            .env("DOCKER_CONFIG", workdir.join(".docker"));
        // `stack deploy` has no --env-file: variables come from the process environment.
        if action.swarm()
            && let Some(f) = env_file
        {
            let text = std::fs::read_to_string(f).map_err(|e| ComposeError::Spawn("stack variables".into(), e))?;
            for (k, v) in env_pairs(&text) {
                cmd.env(k, v);
            }
        }
        if let Some(m) = tls {
            cmd.env("DOCKER_CERT_PATH", tls_dir);
            if m.skip_verify {
                cmd.env("DOCKER_TLS", "1");
            } else {
                cmd.env("DOCKER_TLS_VERIFY", "1");
            }
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| ComposeError::Spawn(self.docker_bin.display().to_string(), e))?;
        let missing = || ComposeError::Spawn("compose output".into(), std::io::Error::other("pipe not captured"));
        let mut out = child.stdout.take().ok_or_else(missing)?;
        let mut err = child.stderr.take().ok_or_else(missing)?;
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

/// `KEY=VALUE` lines of an env file, skipping variables the CLI itself relies on.
fn env_pairs(text: &str) -> Vec<(&str, &str)> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| {
            !k.is_empty()
                && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !matches!(*k, "PATH" | "HOME")
                && !k.starts_with("DOCKER_")
        })
        .collect()
}

/// Writes `ca.pem`, `cert.pem`, `key.pem` as the docker CLI expects them.
fn write_tls(dir: &Path, m: &TlsMaterial) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    for (name, content) in [("ca.pem", &m.ca_pem), ("cert.pem", &m.cert_pem), ("key.pem", &m.key_pem)] {
        let Some(c) = content else { continue };
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        o.open(dir.join(name))?.write_all(c.as_bytes())?;
    }
    Ok(())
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
    fn swarm_args_and_vars() {
        let f = Path::new("/d/docker-compose.yml");
        assert_eq!(
            Compose::args("web", f, Some(Path::new("/d/stack.env")), Action::SwarmDeploy { pull: true, prune: true })
                .join(" "),
            "stack deploy --compose-file /d/docker-compose.yml --with-registry-auth --detach=true --prune --resolve-image always web"
        );
        assert_eq!(Compose::args("web", f, None, Action::SwarmRemove).join(" "), "stack rm web");
        assert_eq!(env_pairs("A=1\nPATH=/x\nDOCKER_HOST=tcp://evil\nB=x=y\nbad line\n"), [("A", "1"), ("B", "x=y")]);
    }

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
        let r = c
            .run(
                &EngineAddr::Unix("/x".into()),
                &Credentials::default(),
                &dir,
                "p",
                Path::new("f.yml"),
                None,
                Action::Stop,
            )
            .await;
        assert!(matches!(r, Err(ComposeError::Failed { .. })));
    }
}
