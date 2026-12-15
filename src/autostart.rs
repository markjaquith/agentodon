//! A login-time event listener, not a Rex API polling loop.
use crate::{assets, launcher, model::text, process, state, transport::Rex};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

const LABEL: &str = "com.agentodon.autostart";
const HEADER: &str = "<!-- Managed by agentodon setup. -->";

fn xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub fn plist(binary: &Path, rex: &Path, root: &Path, path: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{HEADER}\n<plist version=\"1.0\"><dict>\n<key>Label</key><string>{LABEL}</string>\n<key>ProgramArguments</key><array><string>{}</string><string>autostart</string></array>\n<key>RunAtLoad</key><true/><key>KeepAlive</key><true/>\n<key>ThrottleInterval</key><integer>10</integer>\n<key>EnvironmentVariables</key><dict><key>AGENTODON_REX</key><string>{}</string><key>AGENTODON_STATE_DIR</key><string>{}</string><key>PATH</key><string>{}</string></dict>\n<key>StandardOutPath</key><string>{}</string>\n<key>StandardErrorPath</key><string>{}</string>\n</dict></plist>\n",
        xml(&binary.to_string_lossy()),
        xml(&rex.to_string_lossy()),
        xml(&root.to_string_lossy()),
        xml(path),
        xml(&root.join("autostart.log").to_string_lossy()),
        xml(&root.join("autostart.log").to_string_lossy())
    )
}

pub fn configure(remove: bool) -> Result<()> {
    ensure!(cfg!(target_os = "macos"), "Autostart requires macOS");
    let file = state::home()
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist"));
    if file.symlink_metadata().is_ok() {
        ensure!(
            !file.symlink_metadata()?.file_type().is_symlink(),
            "Refusing to replace autostart symlink: {}",
            file.display()
        );
        ensure!(
            fs::read_to_string(&file)?.contains(HEADER),
            "Refusing to replace unmanaged autostart file: {}",
            file.display()
        );
    }
    // SAFETY: getuid has no preconditions.
    let domain = format!("gui/{}", unsafe { libc::getuid() });
    let service = format!("{domain}/{LABEL}");
    let loaded = process::output(
        Command::new("launchctl").args(["print", &service]),
        Duration::from_secs(10),
    )?
    .status
    .success();
    if remove {
        if loaded {
            unload(&service)?;
        }
        if file.exists() {
            fs::remove_file(file)?;
        }
        return Ok(());
    }
    let contents = plist(
        &launcher::binary()?,
        &Rex::discover()?.path,
        &state::root()?,
        &std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".into()),
    );
    let changed = fs::read_to_string(&file).ok().as_deref() != Some(&contents);
    if changed {
        state::atomic_write(&file, contents.as_bytes(), 0o600)?;
        if loaded {
            unload(&service)?;
        }
    }
    if changed || !loaded {
        let output = process::output(
            Command::new("launchctl")
                .args(["bootstrap", &domain])
                .arg(&file),
            Duration::from_secs(10),
        )?;
        ensure!(
            output.status.success(),
            "Enable Agentodon autostart: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

fn unload(service: &str) -> Result<()> {
    let output = process::output(
        Command::new("launchctl").args(["bootout", service]),
        Duration::from_secs(10),
    )?;
    ensure!(
        output.status.success(),
        "Unload Agentodon autostart: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

pub fn run() -> Result<Value> {
    let _lock = state::Lock::acquire(&state::root()?.join("autostart.lock"))?;
    let rex = Rex::discover()?;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let mut child = Command::new(&rex.path)
        .args(["--autostart=false", "do"])
        .arg(assets::directory()?.join("autostart.lua"))
        .arg(format!("uid={uid}"))
        .arg("--all")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = (|| -> Result<()> {
        let mut attempts = HashMap::<(String, String), u8>::new();
        for line in BufReader::new(
            child
                .stdout
                .take()
                .context("Missing autostart event stream")?,
        )
        .lines()
        {
            let event: Value = serde_json::from_str(&line?)?;
            if event["reset"] == true {
                attempts.clear();
                continue;
            }
            if let Some(session) = event["reset_session"].as_str() {
                attempts.retain(|(_, sid), _| sid != session);
                continue;
            }
            let client = text(&event["client"]);
            let session = text(&event["session"]);
            if client.is_empty() || session.is_empty() {
                continue;
            }
            let attempt = attempts.entry((client.into(), session.into())).or_default();
            if *attempt >= 3 {
                continue;
            }
            *attempt += 1;
            match start_session(&rex, session, client, *attempt == 3) {
                Ok(()) => *attempt = 3,
                Err(error) => eprintln!("Autostart {session} for {client}: {error:#}"),
            }
        }
        ensure!(child.wait()?.success(), "Rex autostart event stream exited");
        Ok(())
    })();
    process::terminate(&mut child);
    result?;
    Ok(Value::Null)
}

fn start_session(rex: &Rex, session: &str, client: &str, last_attempt: bool) -> Result<()> {
    let settings = rex.as_client(client, &["do", "agentodon_autostart_config", "--json"])?;
    if settings["enabled"] == true {
        let stable = rex.client(Some(client))?;
        let result = launcher::autostart(rex, session, &stable, last_attempt)?;
        for warning in crate::model::array(&result["warnings"]) {
            eprintln!("Autostart {session} for {client}: {}", text(warning));
        }
    }
    Ok(())
}

/// Restarts the login listener so it runs the installed executable. Only a listener
/// installed for this state directory is touched; isolated runs leave the user's alone.
pub fn restart_listener() -> Result<bool> {
    if !cfg!(target_os = "macos") {
        return Ok(false);
    }
    let file = state::home()
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist"));
    let ours = format!(
        "<key>AGENTODON_STATE_DIR</key><string>{}</string>",
        xml(&state::root()?.to_string_lossy())
    );
    if !fs::read_to_string(&file).is_ok_and(|text| text.contains(HEADER) && text.contains(&ours)) {
        return Ok(false);
    }
    // SAFETY: getuid has no preconditions.
    let service = format!("gui/{}/{LABEL}", unsafe { libc::getuid() });
    let loaded = process::output(
        Command::new("launchctl").args(["print", &service]),
        Duration::from_secs(10),
    )?
    .status
    .success();
    if !loaded {
        return Ok(false);
    }
    let output = process::output(
        Command::new("launchctl").args(["kickstart", "-k", &service]),
        Duration::from_secs(10),
    )?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(true)
}
