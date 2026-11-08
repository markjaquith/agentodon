mod support;
use agentodon::{control, model::array};
use serde_json::{Value, json};
use std::{fs, thread, time::Duration};
use support::Sandbox;

#[test]
fn service_and_cli_preserve_session_scope_without_api_polling() {
    let sandbox = Sandbox::new();
    let _service = sandbox.start();
    let inspect = control::request(&sandbox.client, json!({"command":"inspect"})).unwrap();
    assert_eq!(array(&inspect["agents"]).len(), 1);
    assert_eq!(inspect["session_visibility"], json!({}));
    assert!(control::request(&sandbox.client, json!({"command":"next"})).is_err());
    let result = sandbox
        .command("resolve-next")
        .args(["--session", "s", "--client", &sandbox.client])
        .output()
        .unwrap();
    assert!(result.status.success());
    let agent: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(agent["block_id"], "agent");
    assert_eq!(
        control::request(
            &sandbox.client,
            json!({"command":"resolve-next","session":"foreign"})
        )
        .unwrap(),
        json!(null)
    );
    let before = sandbox.calls();
    thread::sleep(Duration::from_millis(150));
    assert_eq!(sandbox.calls(), before, "Service must not poll Rex");
    assert!(
        control::request(&sandbox.client, json!({"command":"attach","session":"s"})).unwrap()["session_visibility"]
            ["s"]
            == true
    );
    assert_eq!(
        control::request(&sandbox.client, json!({"command":"hide","session":"s"})).unwrap(),
        json!({"visible":false})
    );
    assert_eq!(
        control::request(&sandbox.client, json!({"command":"next","session":"s"})).unwrap(),
        json!({"block_id":"agent"})
    );
    assert!(
        sandbox
            .calls()
            .contains("session.select session_id=s window_id=w")
    );
    assert!(control::request(&sandbox.client, json!({"command":"bogus"})).is_err());
}
#[test]
fn snapshot_hydrates_from_the_event_stream_without_an_attached_sidebar() {
    let sandbox = Sandbox::new();
    let result = sandbox
        .command("snapshot")
        .args(["--session", "s"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let snapshot: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(snapshot["connected"], true);
    assert_eq!(snapshot["agents"][0]["process"], "pi");
    assert!(!sandbox.calls().contains("api call"));
}

#[test]
fn sidebar_start_uses_the_rust_binary_reuses_its_controller_and_detaches_only_its_bars() {
    let sandbox = Sandbox::new();
    let _service = sandbox.start();
    let output = sandbox
        .command("start")
        .args([
            "--session",
            "s",
            "--client",
            &sandbox.client,
            "--width",
            "0.27",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let first: Value = serde_json::from_slice(&output.stdout).unwrap();
    let pid = first["layout_pid"].as_i64().unwrap() as i32;
    struct Controller(i32);
    impl Drop for Controller {
        fn drop(&mut self) {
            if self.0 > 1 && agentodon::launcher::controller_alive(Some(self.0 as u64), "s") {
                unsafe {
                    libc::kill(self.0, libc::SIGTERM);
                }
            }
        }
    }
    let mut controller = Controller(pid);
    assert_eq!(first["sidebar"], "sidebar");
    assert!(sandbox.calls().contains("binary="));
    assert!(!sandbox.calls().contains("python="));
    let second = sandbox
        .command("start")
        .args(["--session", "s", "--client", &sandbox.client])
        .output()
        .unwrap();
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    let second: Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(second["layout_pid"], first["layout_pid"]);
    let state: Value = serde_json::from_slice(
        &fs::read(
            sandbox
                .directory
                .path()
                .join("state/agentodon/s/width.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(state["ratio"], 0.27);
    let stopped = sandbox
        .command("stop")
        .args(["--session", "s", "--client", &sandbox.client])
        .output()
        .unwrap();
    assert!(
        stopped.status.success(),
        "{}",
        String::from_utf8_lossy(&stopped.stderr)
    );
    controller.0 = 0;
    assert_eq!(
        control::request(&sandbox.client, json!({"command":"inspect"})).unwrap()["session_visibility"],
        json!({})
    );
    assert!(
        !sandbox.calls().contains("block.close"),
        "Controller removed its simulated bars before detach; work panes must not be closed"
    );
}
#[test]
fn failed_config_validation_rolls_back_without_touching_custom_settings() {
    let sandbox = Sandbox::new();
    let config = sandbox.directory.path().join("config");
    fs::create_dir(&config).unwrap();
    fs::write(config.join("init.lua"), "-- user config\n").unwrap();
    fs::write(config.join("agentodon-config.lua"), "-- custom\n").unwrap();
    let result = sandbox
        .command("setup")
        .arg("--config-dir")
        .arg(&config)
        .env("AD_CONFIG_FAIL", "1")
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(
        fs::read_to_string(config.join("init.lua")).unwrap(),
        "-- user config\n"
    );
    assert_eq!(
        fs::read_to_string(config.join("agentodon-config.lua")).unwrap(),
        "-- custom\n"
    );
    assert!(!config.join("agentodon.lua").exists());
}
#[test]
fn picker_floating_layout_is_registered_and_reused_without_sidebar_attachment() {
    if agentodon::picker::fzf_executable().is_err() {
        eprintln!("Skipping picker integration test: install fzf 0.74+");
        return;
    }
    let sandbox = Sandbox::new();
    let _service = sandbox.start();
    let mut view = sandbox.view();
    view["windows"][0]["layers"].as_array_mut().unwrap().push(json!({"kind":"floating","layer_id":"popup","blocks":[{"block_id":"picker","label":"Agents"}]}));
    sandbox.set_view(&view);
    let result = sandbox
        .command("picker")
        .args(["--session", "s", "--client", &sandbox.client])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(result["existing"], true);
    assert!(sandbox.calls().contains("session.raise_layer"));
    assert!(!sandbox.calls().contains("session.new_layer"));
    assert_eq!(
        control::request(&sandbox.client, json!({"command":"inspect"})).unwrap()["session_visibility"],
        json!({})
    );
}
