//! Opt-in Rex checks. Never starts, restarts, or stops a user's shared service.
use agentodon::{
    control,
    launcher::sidebar_blocks,
    model::{array, text},
    transport::Rex,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn wait(mut predicate: impl FnMut() -> Result<bool>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if predicate()? {
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "Live integration test timed out");
        thread::sleep(Duration::from_millis(50));
    }
}
fn cli(client: &str, session: &str, action: &str) -> Result<Value> {
    let output = Command::new(env!("CARGO_BIN_EXE_agentodon"))
        .args([action, "--session", session, "--client", client])
        .output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(if output.stdout.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&output.stdout)?
    })
}
struct Sessions {
    rex: Rex,
    client: String,
    sessions: Vec<String>,
}
impl Drop for Sessions {
    fn drop(&mut self) {
        for session in &self.sessions {
            let _ = cli(&self.client, session, "stop");
            let _ = self.rex.run(&["kill", session]);
        }
    }
}

#[test]
#[ignore = "Explicit live Rex test; requires an existing service and the built protocol-fixture example"]
fn live_sessions_share_tracking_but_keep_sidebar_visibility_independent() -> Result<()> {
    let rex = Rex::discover()?;
    let client = rex.client(std::env::var("REX_CLIENT").ok().as_deref())?;
    let before = control::request(&client, json!({"command":"inspect"}))
        .context("Start Agentodon before this opt-in test; it will not replace your service")?;
    let binary = std::path::Path::new(env!("CARGO_BIN_EXE_agentodon"));
    let fixture = binary
        .parent()
        .context("Binary needs parent")?
        .join("examples/protocol-fixture");
    ensure!(
        fixture.is_file(),
        "First run cargo build --example protocol-fixture"
    );
    let directory = tempfile::tempdir()?;
    let mut owned = Sessions {
        rex: rex.clone(),
        client: client.clone(),
        sessions: Vec::new(),
    };
    for name in ["Agentodon Rust test A", "Agentodon Rust test B"] {
        let state = directory.path().join(name);
        std::fs::write(&state, "idle")?;
        let created = rex.run(&[
            "new",
            name,
            "--window",
            "Fixture",
            "--json",
            "--shell",
            "none",
            "--",
            &fixture.to_string_lossy(),
            &state.to_string_lossy(),
        ])?;
        let session = text(&created["session_id"]).to_owned();
        ensure!(!session.is_empty(), "Missing created session ID");
        owned.sessions.push(session.clone());
        cli(&client, &session, "start")?;
        ensure!(sidebar_blocks(&rex.api("session.view", Some(&session), json!({}))?).is_empty());
        cli(&client, &session, "toggle")?;
        wait(|| {
            Ok(sidebar_blocks(&rex.api("session.view", Some(&session), json!({}))?).len() == 1)
        })?;
        std::fs::write(&state, "working")?;
        wait(|| {
            Ok(array(&control::request(&client,json!({"command":"inspect","session":session}))?["agents"]).iter().any(|a|a["state"]=="working"))
        })?;
    }
    let first = &owned.sessions[0];
    let second = &owned.sessions[1];
    let second_view = rex.api("session.view", Some(second), json!({}))?;
    let second_bars: Vec<_> = sidebar_blocks(&second_view)
        .iter()
        .map(|b| b["block_id"].clone())
        .collect();
    cli(&client, first, "hide")?;
    wait(|| Ok(sidebar_blocks(&rex.api("session.view", Some(first), json!({}))?).is_empty()))?;
    let current_second = rex.api("session.view", Some(second), json!({}))?;
    ensure!(
        sidebar_blocks(&current_second)
            .iter()
            .map(|b| b["block_id"].clone())
            .collect::<Vec<_>>()
            == second_bars,
        "Visibility leaked to another session"
    );
    cli(&client, first, "show")?;
    wait(|| Ok(sidebar_blocks(&rex.api("session.view", Some(first), json!({}))?).len() == 1))?;
    drop(owned);
    let after = control::request(&client, json!({"command":"inspect"}))?;
    ensure!(after["pid"] == before["pid"], "Shared service was replaced");
    for sid in before["session_visibility"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(sid, _)| sid)
    {
        ensure!(
            after["session_visibility"][sid] == before["session_visibility"][sid],
            "User session visibility changed"
        );
    }
    Ok(())
}
