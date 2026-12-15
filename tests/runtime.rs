mod support;
use agentodon::{control, model::array};
use serde_json::{Value, json};
use std::{fs, thread, time::Duration};
use support::Sandbox;

#[test]
fn font_scale_is_shared_by_sidebar_id_and_survives_restart() {
    let sandbox = Sandbox::new();
    let service = sandbox.start();
    let adjust = |sidebar, session, direction| {
        control::request(
            &sandbox.client,
            json!({"command":"font-scale","sidebar":sidebar,"session":session,"direction":direction}),
        )
        .unwrap()["scale"]
            .clone()
    };
    assert_eq!(adjust("agents", "s", "larger"), 110);
    assert_eq!(adjust("agents", "other", "larger"), 120);
    assert_eq!(adjust("compact", "s", "smaller"), 90);
    drop(service);
    let _service = sandbox.start();
    let inspect = control::request(&sandbox.client, json!({"command":"inspect"})).unwrap();
    assert_eq!(
        inspect["sidebar_font_scales"],
        json!({"agents":120,"compact":90})
    );
}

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
    // Navigation reaches agents in other sessions.
    assert_eq!(
        control::request(
            &sandbox.client,
            json!({"command":"resolve-next","session":"foreign"})
        )
        .unwrap()["block_id"],
        "agent"
    );
    let before = sandbox.calls();
    thread::sleep(Duration::from_millis(150));
    assert_eq!(sandbox.calls(), before, "Service must not poll Rex");
    assert!(
        control::request(&sandbox.client, json!({"command":"attach","session":"s"})).unwrap()["session_visibility"]
            ["s"]
            == false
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
    // The switcher may choose an agent in another session; the app switches to it.
    let before = sandbox.calls().matches("session.select").count();
    assert_eq!(
        control::request(
            &sandbox.client,
            json!({"command":"focus","session":"foreign","block":"agent"})
        )
        .unwrap(),
        json!({"block_id":"agent"})
    );
    assert_eq!(
        sandbox
            .calls()
            .matches("session.select session_id=s window_id=w")
            .count(),
        before + 1
    );
    assert!(
        control::request(
            &sandbox.client,
            json!({"command":"focus","session":"s","block":"missing"})
        )
        .is_err()
    );
    assert!(control::request(&sandbox.client, json!({"command":"bogus"})).is_err());
}
#[test]
fn closed_sessions_are_forgotten_once_rex_is_hydrated() {
    let sandbox = Sandbox::new();
    let root = sandbox.directory.path().join("state/agentodon");
    fs::create_dir_all(&root).unwrap();
    let registry = root.join(format!("{}.json", sandbox.client));
    let sessions = json!({"s":{"layout_pid":null},"closed":{"layout_pid":null}});
    fs::write(
        &registry,
        json!({"client_id":sandbox.client,"sessions":sessions}).to_string(),
    )
    .unwrap();
    let _service = sandbox.start();
    let mut attached = Value::Null;
    for _ in 0..100 {
        let saved: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
        attached = saved["sessions"].clone();
        if attached.get("closed").is_none() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(attached, json!({"s":{"layout_pid":null}}));
    let inspect = control::request(&sandbox.client, json!({"command":"inspect"})).unwrap();
    assert_eq!(inspect["session_sidebars"].as_object().unwrap().len(), 1);
    assert!(inspect["session_sidebars"].get("s").is_some());
}
#[test]
fn shutdown_retires_state_left_behind_by_a_restarted_app() {
    let sandbox = Sandbox::new();
    let root = sandbox.directory.path().join("state/agentodon");
    let history = root.join("history");
    fs::create_dir_all(&history).unwrap();
    let legacy = root.join("client-old.json");
    fs::write(
        &legacy,
        json!({"client_id":"client:old","sessions":{},"pickers":{}}).to_string(),
    )
    .unwrap();
    let tracking = json!({"version":1,"tracked":{}}).to_string();
    let legacy_history = history.join(format!("{}.json", agentodon::state::key("client:old")));
    fs::write(&legacy_history, &tracking).unwrap();
    let result = sandbox
        .command("shutdown")
        .args(["--client", &sandbox.client])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!legacy.exists());
    let adopted = history.join(format!("{}.json", agentodon::state::key(&sandbox.client)));
    assert_eq!(fs::read_to_string(adopted).unwrap(), tracking);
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
fn sidebar_controls_switch_exclusive_peers_and_custom_content_execs_without_a_shell() {
    let sandbox = Sandbox::new();
    let _service = sandbox.start();
    let catalog = json!({"bars":[
        {"id":"agents","title":"Agents","kind":"agents","visible":true,"exclusive":"primary"},
        {"id":"files","title":"Files","command":["/usr/bin/printf","%s\\n","literal ; $(not-a-command)","{session}"],"exclusive":"primary","focus":"retain"}
    ]});
    fs::write(
        sandbox.directory.path().join("catalog"),
        catalog.to_string(),
    )
    .unwrap();
    struct Cleanup {
        pid: Option<i32>,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if let Some(pid) = self.pid {
                if agentodon::launcher::controller_alive(Some(pid as u64), "s") {
                    unsafe {
                        libc::kill(pid, libc::SIGTERM);
                    }
                }
            }
        }
    }
    let mut cleanup = Cleanup { pid: None };
    let result = sandbox
        .command("show")
        .args([
            "--session",
            "s",
            "--client",
            &sandbox.client,
            "--sidebar",
            "files",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let registry: Value = serde_json::from_slice(
        &fs::read(sandbox.directory.path().join(format!(
            "state/agentodon/{}.json",
            sandbox.client.replace(':', "-")
        )))
        .unwrap(),
    )
    .unwrap();
    cleanup.pid = registry["sessions"]["s"]["layout_pid"]
        .as_i64()
        .map(|pid| pid as i32);
    let result: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(result["sidebars"], json!({"agents":false,"files":true}));
    let inspect =
        control::request(&sandbox.client, json!({"command":"inspect","session":"s"})).unwrap();
    assert_eq!(inspect["session_sidebars"]["s"], result["sidebars"]);
    let command = sandbox
        .command("run-sidebar")
        .args([
            "--session",
            "s",
            "--client",
            &sandbox.client,
            "--sidebar",
            "files",
        ])
        .output()
        .unwrap();
    assert!(
        command.status.success(),
        "{}",
        String::from_utf8_lossy(&command.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&command.stdout),
        "\x1b]2;Files\x07literal ; $(not-a-command)\ns\n"
    );
    let hidden = sandbox
        .command("toggle")
        .args([
            "--session",
            "s",
            "--client",
            &sandbox.client,
            "--sidebar",
            "files",
        ])
        .output()
        .unwrap();
    assert!(hidden.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&hidden.stdout).unwrap()["sidebars"],
        json!({"agents":false,"files":false})
    );
}

#[test]
fn hiding_an_unattached_sidebar_persists_preference_without_starting_service_or_layout() {
    let sandbox = Sandbox::new();
    fs::write(
        sandbox.directory.path().join("catalog"),
        json!({"bars":[{"id":"files","title":"Files","command":["/bin/cat"]}]}).to_string(),
    )
    .unwrap();
    let result = sandbox
        .command("hide")
        .args([
            "--session",
            "s",
            "--client",
            &sandbox.client,
            "--sidebar",
            "files",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(control::request(&sandbox.client, json!({"command":"inspect"})).is_err());
    assert!(!sandbox.calls().contains("do -s"));
    let state: Value = serde_json::from_slice(
        &fs::read(
            sandbox
                .directory
                .path()
                .join("state/agentodon/s/sidebars.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(state["visible"], json!({"files":false}));
    let bad = sandbox
        .command("show")
        .args([
            "--session",
            "s",
            "--client",
            &sandbox.client,
            "--sidebar",
            "typo",
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(!sandbox.calls().contains("do -s"));
}

#[test]
fn old_services_cannot_misinterpret_a_custom_sidebar_request() {
    let sandbox = Sandbox::new();
    fs::write(
        sandbox.directory.path().join("catalog"),
        json!({"bars":[{"id":"files","title":"Files","command":["/bin/cat"]}]}).to_string(),
    )
    .unwrap();
    let (send, receive) = crossbeam_channel::unbounded();
    let server = control::Server::start(&sandbox.client, send).unwrap();
    let responder = thread::spawn(move || {
        let mut count = 0;
        while let Ok(request) = receive.recv() {
            assert_eq!(
                request.command["command"], "inspect",
                "No mutating request may reach an older service"
            );
            count += 1;
            request.response.send(json!({"ok":true,"result":{"session_visibility":{"s":true},"visible":true,"pid":123}})).unwrap();
        }
        count
    });
    let result = sandbox
        .command("show")
        .args([
            "--session",
            "s",
            "--client",
            &sandbox.client,
            "--sidebar",
            "files",
        ])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Restart Agentodon"));
    assert!(!sandbox.calls().contains("do -s"));
    drop(server);
    assert!(responder.join().unwrap() > 0);
}

#[test]
fn sidebar_start_uses_the_rust_binary_reuses_its_controller_and_detaches_only_its_bars() {
    let sandbox = Sandbox::new();
    sandbox.configure_visible_agents();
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
    if agentodon::picker::discover_fzf().is_err() {
        eprintln!("Skipping picker integration test: install fzf 0.74+");
        return;
    }
    let sandbox = Sandbox::new();
    let _service = sandbox.start();
    let mut view = sandbox.view();
    view["windows"][0]["layers"].as_array_mut().unwrap().push(json!({"kind":"floating","layer_id":"popup","blocks":[{"block_id":"picker","label":"Agents"}]}));
    sandbox.set_view(&view);
    fs::write(
        sandbox.directory.path().join(format!("state/agentodon/{}.json", sandbox.client)),
        json!({"client_id":sandbox.client,"sessions":{},"pickers":{"popup":{"session_id":"s","block_id":"picker","revision":1}}}).to_string(),
    ).unwrap();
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
/// Stops services and controllers that `start` spawned for the sandbox client.
struct Shutdown<'a>(&'a Sandbox);
impl Drop for Shutdown<'_> {
    fn drop(&mut self) {
        let _ = self
            .0
            .command("shutdown")
            .args(["--client", &self.0.client])
            .output();
    }
}
fn run(sandbox: &Sandbox, args: &[&str]) -> Value {
    let output = sandbox.command(args[0]).args(&args[1..]).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or(Value::Null)
}
fn suspended(sandbox: &Sandbox) -> Value {
    serde_json::from_slice::<Value>(
        &fs::read(
            sandbox
                .directory
                .path()
                .join("state/agentodon/s/autostart.json"),
        )
        .unwrap(),
    )
    .unwrap()["suspended"]
        .clone()
}
#[test]
fn broken_sidebars_never_stop_the_session_and_restart_resumes_only_running_sessions() {
    let sandbox = Sandbox::new();
    let _shutdown = Shutdown(&sandbox);
    // Hidden bars: the controller's view has no sidebar panes.
    fs::copy(
        sandbox.directory.path().join("view"),
        sandbox.directory.path().join("sidebar-view"),
    )
    .unwrap();
    fs::write(
        sandbox.directory.path().join("catalog"),
        json!({"bars":[
            {"id":"agents","title":"Agents","kind":"agents"},
            {"id":"files","title":"Files","command":["/nonexistent/files"]}
        ]})
        .to_string(),
    )
    .unwrap();
    let client = sandbox.client.clone();
    let first = run(&sandbox, &["start", "--session", "s", "--client", &client]);
    let pid = first["layout_pid"].as_u64();
    assert!(agentodon::launcher::controller_alive(pid, "s"));
    assert!(
        first["warnings"][0]
            .as_str()
            .unwrap()
            .contains("executable not found")
    );
    let restarted = run(&sandbox, &["restart", "--client", &client]);
    assert_eq!(restarted["started"], json!(["s"]));
    assert_eq!(restarted["failed"], json!({}));
    // Isolated runs never touch the user's login listener.
    assert_eq!(restarted["autostart_restarted"], false);
    assert!(!agentodon::launcher::controller_alive(pid, "s"));
    let registry: Value = serde_json::from_slice(
        &fs::read(
            sandbox
                .directory
                .path()
                .join(format!("state/agentodon/{client}.json")),
        )
        .unwrap(),
    )
    .unwrap();
    let next = registry["sessions"]["s"]["layout_pid"].as_u64();
    assert_ne!(next, pid);
    assert!(agentodon::launcher::controller_alive(next, "s"));
    assert_eq!(suspended(&sandbox), false);
    // An explicitly stopped session stays stopped across a restart.
    run(&sandbox, &["stop", "--session", "s", "--client", &client]);
    let restarted = run(&sandbox, &["restart", "--client", &client]);
    assert_eq!(restarted["started"], json!([]));
    assert!(!agentodon::launcher::controller_alive(next, "s"));
    assert_eq!(suspended(&sandbox), true);
}
#[test]
fn an_unreadable_sidebar_config_still_starts_the_session() {
    let sandbox = Sandbox::new();
    let _shutdown = Shutdown(&sandbox);
    fs::copy(
        sandbox.directory.path().join("view"),
        sandbox.directory.path().join("sidebar-view"),
    )
    .unwrap();
    fs::write(sandbox.directory.path().join("catalog"), r#"{"bars":[]}"#).unwrap();
    let client = sandbox.client.clone();
    let result = run(&sandbox, &["start", "--session", "s", "--client", &client]);
    assert!(agentodon::launcher::controller_alive(
        result["layout_pid"].as_u64(),
        "s"
    ));
    assert!(
        result["warnings"][0]
            .as_str()
            .unwrap()
            .contains("saved sidebars")
    );
    assert_eq!(result["catalog"]["bars"][0]["id"], "agents");
}
