//! Session ownership lives on the Rex host, not in a device's app registry.
//! All lifecycle callers take this lock before an app lifecycle lock. No timers
//! or network leases are needed: Rex connection events trigger reconciliation.
use crate::{launcher, model::array, state, transport::Rex};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Owner {
    pub client: String,
    pub layout_pid: u64,
}

pub fn lock(session: &str) -> Result<state::Lock> {
    state::Lock::acquire(&state::session_dir(session)?.join("coordinator.lock"))
}

pub fn owner(session: &str) -> Result<Option<Owner>> {
    let path = state::session_dir(session)?.join("coordinator.json");
    if !path.exists() {
        return Ok(None);
    }
    Ok(serde_json::from_value(state::read_json(&path)?)?)
}

pub fn save(session: &str, owner: Option<&Owner>) -> Result<()> {
    state::write_json(
        &state::session_dir(session)?.join("coordinator.json"),
        &serde_json::to_value(owner)?,
    )
}

/// Upgrade without opening a second controller beside an older installation.
/// Existing app registries are authoritative until the session record exists.
/// Never resolve an already-conflicting layout by killing arbitrary processes.
pub fn recover(session: &str) -> Result<Option<Owner>> {
    if let Some(owner) = owner(session)? {
        return Ok(Some(owner));
    }
    let mut candidates = Vec::new();
    for entry in std::fs::read_dir(state::root()?)? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "json") || !path.is_file() {
            continue;
        }
        let Ok(registry) = state::read_json(&path) else {
            continue;
        };
        let Some(client) = registry["client_id"].as_str() else {
            continue;
        };
        let Some(pid) = registry["sessions"][session]["layout_pid"].as_u64() else {
            continue;
        };
        if launcher::controller_alive(Some(pid), session) {
            candidates.push(Owner {
                client: client.into(),
                layout_pid: pid,
            });
        }
    }
    ensure!(
        candidates.len() <= 1,
        "Multiple Agentodon controllers already manage this session; stop them before enabling coordination"
    );
    let owner = candidates.pop();
    if let Some(owner) = &owner {
        save(session, Some(owner))?;
    }
    Ok(owner)
}

pub fn suspended(session: &str) -> Result<bool> {
    let path = state::session_dir(session)?.join("autostart.json");
    Ok(path.exists() && state::read_json(&path)?["suspended"] == true)
}

pub fn suspend(session: &str, suspended: bool) -> Result<()> {
    state::write_json(
        &state::session_dir(session)?.join("autostart.json"),
        &json!({"suspended": suspended}),
    )
}

impl Owner {
    pub fn alive(&self, session: &str) -> bool {
        launcher::controller_alive(Some(self.layout_pid), session)
            && launcher::inspect(&self.client)
                .is_some_and(|v| v["session_visibility"].get(session).is_some())
    }

    pub fn attached(&self, rex: &Rex, session: &str) -> Result<bool> {
        let clients = rex.api("session.list_clients", Some(session), json!({}))?;
        Ok(app_present(&clients, &self.client))
    }
}

pub fn app_present(clients: &Value, client: &str) -> bool {
    array(&clients["clients"]).iter().any(|c| {
        c["info"]["kind"] == "app"
            && c["connection_state"] != "lost"
            && (c["client_id"] == client || c["info"]["label"] == client)
    })
}
