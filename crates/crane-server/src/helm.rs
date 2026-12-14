//! Runs the `helm` binary (ADR 0012) in an isolated home: a fresh temporary directory
//! holds its cache, configuration, the kubeconfig (a short-lived user token) and the
//! values file, and goes away after the call. The environment is cleared except `PATH`.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;

const MAX_OUTPUT: u64 = 32 << 20;

#[derive(Debug, thiserror::Error)]
pub enum HelmError {
    #[error("cannot run helm: {0}")]
    Spawn(std::io::Error),
    #[error("helm timed out after {0:?}")]
    Timeout(Duration),
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Files placed in the isolated home before running.
#[derive(Debug, Default)]
pub struct Inputs<'a> {
    pub kubeconfig: Option<&'a str>,
    pub values: Option<&'a str>,
}

/// Runs `helm args...`; `{values}` in an argument is replaced by the values file path.
/// Returns standard output.
pub async fn run(bin: &str, args: &[String], inputs: Inputs<'_>, timeout: Duration) -> Result<String, HelmError> {
    let home = tempfile::Builder::new().prefix("crane-helm-").tempdir()?;
    let h = home.path();
    let write = |name: &str, content: &str| -> std::io::Result<String> {
        let p = h.join(name);
        write_private(&p, content.as_bytes())?;
        Ok(p.display().to_string())
    };
    let kubeconfig = inputs.kubeconfig.map(|k| write("kubeconfig", k)).transpose()?;
    let values = inputs.values.map(|v| write("values.yaml", v)).transpose()?;
    let args: Vec<String> = args
        .iter()
        .map(|a| match (&values, a.as_str()) {
            (Some(v), "{values}") => v.clone(),
            _ => a.clone(),
        })
        .collect();
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(&args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", h)
        .env("HELM_CACHE_HOME", h.join("cache"))
        .env("HELM_CONFIG_HOME", h.join("config"))
        .env("HELM_DATA_HOME", h.join("data"))
        .env("KUBECONFIG", kubeconfig.unwrap_or_else(|| h.join("no-kubeconfig").display().to_string()))
        .current_dir(h)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(HelmError::Spawn)?;
    let (mut out, mut err) = (child.stdout.take(), child.stderr.take());
    let work = async {
        let (mut o, mut e) = (Vec::new(), Vec::new());
        let read_out = async {
            if let Some(s) = out.as_mut() {
                s.take(MAX_OUTPUT).read_to_end(&mut o).await?;
            }
            Ok::<_, std::io::Error>(())
        };
        let read_err = async {
            if let Some(s) = err.as_mut() {
                s.take(MAX_OUTPUT).read_to_end(&mut e).await?;
            }
            Ok::<_, std::io::Error>(())
        };
        let (a, b) = tokio::join!(read_out, read_err);
        a?;
        b?;
        let status = child.wait().await?;
        Ok::<_, std::io::Error>((status, o, e))
    };
    let (status, o, e) = tokio::time::timeout(timeout, work).await.map_err(|_| HelmError::Timeout(timeout))??;
    if !status.success() {
        let mut msg = String::from_utf8_lossy(&e).trim().to_owned();
        msg = msg.trim_start_matches("Error: ").to_owned();
        msg.truncate(4000);
        return Err(HelmError::Failed(if msg.is_empty() { format!("helm exited with {status}") } else { msg }));
    }
    Ok(String::from_utf8_lossy(&o).into_owned())
}

#[cfg(unix)]
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    f.write_all(data)
}

#[cfg(not(unix))]
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn isolated_environment_and_errors() {
        // `sh` stands in for helm: show what the child sees.
        let args = [
            "-c".to_owned(),
            "echo $HOME $KUBECONFIG; cat \"$1\"; echo ${SECRET:-unset}".to_owned(),
            "x".into(),
            "{values}".into(),
        ];
        let out = run("sh", &args, Inputs { kubeconfig: Some("kc"), values: Some("a: 1\n") }, Duration::from_secs(5))
            .await
            .unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].contains("crane-helm-") && lines[0].ends_with("/kubeconfig"), "{out}");
        assert_eq!(&lines[1..], ["a: 1", "unset"]);
        let fail = run(
            "sh",
            &["-c".into(), "echo 'Error: boom' >&2; exit 1".into()],
            Inputs::default(),
            Duration::from_secs(5),
        )
        .await;
        assert!(matches!(fail, Err(HelmError::Failed(m)) if m == "boom"));
        let slow = run("sh", &["-c".into(), "sleep 5".into()], Inputs::default(), Duration::from_millis(200)).await;
        assert!(matches!(slow, Err(HelmError::Timeout(_))));
        assert!(matches!(
            run("/nonexistent/helm", &[], Inputs::default(), Duration::from_secs(1)).await,
            Err(HelmError::Spawn(_))
        ));
    }
}
