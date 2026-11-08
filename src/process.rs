//! Bounded requests and owned subprocess lifetimes.
use anyhow::{Context, Result, bail};
use std::{
    io::Read,
    process::{Child, Command, Output, Stdio},
    thread,
    time::Duration,
};
use wait_timeout::ChildExt;

pub fn output(command: &mut Command, timeout: Duration) -> Result<Output> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Start subprocess")?;
    let mut stdout = child.stdout.take().context("Missing child stdout")?;
    let mut stderr = child.stderr.take().context("Missing child stderr")?;
    let out = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let err = thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).map(|_| bytes)
    });
    let status = child.wait_timeout(timeout)?;
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let stdout = out
        .join()
        .map_err(|_| anyhow::anyhow!("Output reader panicked"))??;
    let stderr = err
        .join()
        .map_err(|_| anyhow::anyhow!("Error reader panicked"))??;
    let Some(status) = status else {
        bail!("Subprocess timed out after {} seconds", timeout.as_secs());
    };
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}
pub fn terminate(child: &mut Child) {
    if child.try_wait().ok().flatten().is_some() {
        return;
    }
    // SAFETY: kill accepts a child PID and a valid signal; failures are handled by wait/kill.
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    if child
        .wait_timeout(Duration::from_secs(2))
        .ok()
        .flatten()
        .is_none()
    {
        let _ = child.kill();
    }
    let _ = child.wait();
}
pub fn executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.is_file()
        && path
            .metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}
pub fn which(name: &str) -> Option<std::path::PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|p| p.join(name))
        .find(|p| executable(p))
}
