mod support;

use agentodon::{control, launcher, transport::resolve_client};
use serde_json::{Value, json};
use std::{fs, process::Output};
use support::Sandbox;

struct Cleanup<'a> {
    sandbox: &'a Sandbox,
    clients: Vec<String>,
}
impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        for client in &self.clients {
            let _ = self
                .sandbox
                .command("shutdown")
                .args(["--client", client])
                .output();
        }
    }
}

fn value(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    if output.stdout.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

fn clients(sandbox: &Sandbox, a: &str, b: &str, a_lost: bool) {
    fs::write(
        sandbox.directory.path().join("clients"),
        json!({"clients":[
            {"client_id":a,"info":{"kind":"app"},"connection_state":if a_lost {"lost"} else {"connected"}},
            {"client_id":b,"info":{"kind":"app"},"connection_state":"connected"}
        ]})
        .to_string(),
    )
    .unwrap();
}

#[test]
fn simultaneous_devices_elect_one_layout_and_share_visibility_without_polling() {
    let sandbox = Sandbox::new();
    fs::copy(
        sandbox.directory.path().join("view"),
        sandbox.directory.path().join("sidebar-view"),
    )
    .unwrap();
    let a = sandbox.client.clone();
    let b = format!("{a}-other");
    let _cleanup = Cleanup {
        sandbox: &sandbox,
        clients: vec![a.clone(), b.clone()],
    };
    clients(&sandbox, &a, &b, false);
    let first = sandbox
        .command("start")
        .args(["--session", "s", "--client", &a])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let second = sandbox
        .command("start")
        .args(["--session", "s", "--client", &b])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    assert!(first.wait_with_output().unwrap().status.success());
    assert!(second.wait_with_output().unwrap().status.success());
    let owner: Value = serde_json::from_slice(
        &fs::read(
            sandbox
                .directory
                .path()
                .join("state/agentodon/s/coordinator.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let owner_client = owner["client"].as_str().unwrap();
    let follower = if owner_client == a { &b } else { &a };
    assert_eq!(sandbox.calls().matches("do -s s ").count(), 1);
    value(
        sandbox
            .command("next")
            .args(["--session", "s", "--client", follower])
            .output()
            .unwrap(),
    );
    assert!(sandbox.calls().contains(&format!(
        "-C {follower} do session.select session_id=s window_id=w"
    )));
    assert!(!sandbox.calls().contains("block.close"));
    // Simulate an upgrade from app registries without a session ownership file.
    // The existing controller must be adopted, never duplicated.
    fs::remove_file(
        sandbox
            .directory
            .path()
            .join("state/agentodon/s/coordinator.json"),
    )
    .unwrap();
    let recovered = value(
        sandbox
            .command("start")
            .args(["--session", "s", "--client", follower])
            .output()
            .unwrap(),
    );
    assert_eq!(recovered["coordinator"], owner_client);
    assert_eq!(sandbox.calls().matches("do -s s ").count(), 1);
    let before = sandbox.calls();
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert_eq!(sandbox.calls(), before, "Coordination must not poll Rex");
    assert_eq!(
        value(
            sandbox
                .command("toggle")
                .args(["--session", "s", "--client", follower])
                .output()
                .unwrap()
        )["visible"],
        true
    );
    for client in [&a, &b] {
        assert_eq!(
            control::request(client, json!({"command":"inspect","session":"s"})).unwrap()["visible"],
            true
        );
    }
    // Direct IPC, not just the CLI, must forward mutations to the coordinator.
    assert_eq!(
        control::request(follower, json!({"command":"hide","session":"s"})).unwrap(),
        json!({"visible":false})
    );
    assert_eq!(sandbox.calls().matches("do -s s ").count(), 1);
    // Shutting down a follower must not close shared panes or stop the owner.
    value(
        sandbox
            .command("shutdown")
            .args(["--client", follower])
            .output()
            .unwrap(),
    );
    assert!(launcher::controller_alive(
        owner["layout_pid"].as_u64(),
        "s"
    ));
    assert!(!sandbox.calls().contains("block.close"));
}

#[test]
fn handoff_preserves_catalog_hidden_state_and_width_and_stop_prevents_resurrection() {
    let sandbox = Sandbox::new();
    sandbox.configure_visible_agents();
    let a = sandbox.client.clone();
    let b = format!("{a}-other");
    let _cleanup = Cleanup {
        sandbox: &sandbox,
        clients: vec![a.clone(), b.clone()],
    };
    clients(&sandbox, &a, &b, false);
    let first = value(
        sandbox
            .command("start")
            .args(["--session", "s", "--client", &a, "--width", "0.27"])
            .output()
            .unwrap(),
    );
    let pid = first["layout_pid"].as_u64().unwrap();
    // A follower's local defaults must not replace the shared catalog.
    fs::write(
        sandbox.directory.path().join("catalog"),
        json!({"bars":[{"id":"files","title":"Files","command":["/bin/cat"]}]}).to_string(),
    )
    .unwrap();
    let follower = value(
        sandbox
            .command("start")
            .args(["--session", "s", "--client", &b])
            .output()
            .unwrap(),
    );
    assert_eq!(follower["coordinator"], a);
    assert_eq!(follower["catalog"]["bars"][0]["id"], "agents");
    value(
        sandbox
            .command("hide")
            .args(["--session", "s", "--client", &b])
            .output()
            .unwrap(),
    );
    clients(&sandbox, &a, &b, true);
    // The shim represents the layout after the visibility stream hid the bar.
    fs::copy(
        sandbox.directory.path().join("view"),
        sandbox.directory.path().join("sidebar-view"),
    )
    .unwrap();
    fs::write(
        sandbox.directory.path().join("auto-events"),
        format!("{}\n", json!({"client":b,"session":"s"})),
    )
    .unwrap();
    // Exercise the actual event listener's takeover path, not a manual start.
    let auto = sandbox.command("autostart").output().unwrap();
    assert!(
        auto.status.success(),
        "{}",
        String::from_utf8_lossy(&auto.stderr)
    );
    let next: Value = serde_json::from_slice(
        &fs::read(
            sandbox
                .directory
                .path()
                .join("state/agentodon/s/coordinator.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(next["client"], b);
    assert_ne!(next["layout_pid"], pid);
    // Reconciliation after the old controller's exit must not apply the new
    // owner's unrelated defaults or start another layout.
    let auto = sandbox.command("autostart").output().unwrap();
    assert!(
        auto.status.success(),
        "{}",
        String::from_utf8_lossy(&auto.stderr)
    );
    assert_eq!(sandbox.calls().matches("do -s s ").count(), 2);
    let next = value(
        sandbox
            .command("inspect")
            .args(["--session", "s", "--client", &b])
            .output()
            .unwrap(),
    );
    let owner: Value = serde_json::from_slice(
        &fs::read(
            sandbox
                .directory
                .path()
                .join("state/agentodon/s/coordinator.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let next_pid = owner["layout_pid"].as_u64();
    assert!(!launcher::controller_alive(Some(pid), "s"));
    assert_eq!(next["visible"], false);
    assert_eq!(next["sidebars"][0]["id"], "agents");
    let width: Value = serde_json::from_slice(
        &fs::read(
            sandbox
                .directory
                .path()
                .join("state/agentodon/s/width.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(width["ratio"], 0.27);
    // The departed device's stale registry no longer gives it layout authority.
    value(
        sandbox
            .command("shutdown")
            .args(["--client", &a])
            .output()
            .unwrap(),
    );
    assert!(launcher::controller_alive(next_pid, "s"));
    value(
        sandbox
            .command("stop")
            .args(["--session", "s", "--client", &b])
            .output()
            .unwrap(),
    );
    let suspension: Value = serde_json::from_slice(
        &fs::read(
            sandbox
                .directory
                .path()
                .join("state/agentodon/s/autostart.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(suspension["suspended"], true);
    assert!(!launcher::controller_alive(next_pid, "s"));
    let auto = sandbox.command("autostart").output().unwrap();
    assert!(auto.status.success());
    assert!(!launcher::controller_alive(next_pid, "s"));
    assert_eq!(sandbox.calls().matches("do -s s ").count(), 2);
}

#[test]
fn duplicate_device_labels_keep_explicit_ids_instead_of_routing_to_the_wrong_app() {
    let clients = json!([
        {"client_id":"client:a","info":{"kind":"app","label":"Mac"}},
        {"client_id":"client:b","info":{"kind":"app","label":"Mac"}}
    ]);
    assert_eq!(
        resolve_client(&clients, Some("client:a")).unwrap(),
        "client:a"
    );
    assert_eq!(
        resolve_client(&clients, Some("client:b")).unwrap(),
        "client:b"
    );
    assert!(resolve_client(&clients, Some("Mac")).is_err());
    assert!(resolve_client(&clients, None).is_err());
}

#[test]
fn a_device_never_adopts_another_devices_existing_picker() {
    if agentodon::picker::discover_fzf().is_err() {
        eprintln!("Skipping picker integration test: install fzf 0.74+");
        return;
    }
    let sandbox = Sandbox::new();
    let _service = sandbox.start();
    let a = sandbox.client.clone();
    let b = format!("{a}-other");
    let _cleanup = Cleanup {
        sandbox: &sandbox,
        clients: vec![b.clone()],
    };
    clients(&sandbox, &a, &b, false);
    let mut view = sandbox.view();
    view["windows"][0]["layers"].as_array_mut().unwrap().push(json!({
        "kind":"floating","layer_id":"foreign","blocks":[{"block_id":"foreign-picker","label":"Agents"}]
    }));
    sandbox.set_view(&view);
    let opened = value(
        sandbox
            .command("picker")
            .args(["--session", "s", "--client", &b])
            .output()
            .unwrap(),
    );
    assert_ne!(opened["existing"], true);
    assert!(sandbox.calls().contains("session.new_layer"));
    assert!(!sandbox.calls().contains("session.raise_layer"));
}
