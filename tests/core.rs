use agentodon::{
    control::{Server, Subscription, request_at},
    model::Model,
    process,
    service::Service,
    sidebars::Sidebars,
    state::History,
    transport::{Rex, resolve_client},
};
use crossbeam_channel::unbounded;
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    process::Command,
    time::Duration,
};

#[test]
fn private_socket_replies_and_streams_latest_snapshots_to_multiple_views() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("s");
    let (commands_tx, commands) = unbounded();
    let server = Server::at(path.clone(), commands_tx).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let initial = json!({"connected":true,"agents":[],"selected":null});
    server.publish(initial.clone());
    let (send_a, receive_a) = unbounded();
    let (send_b, receive_b) = unbounded();
    let a = Subscription::at(path.clone(), send_a).unwrap();
    let b = Subscription::at(path.clone(), send_b).unwrap();
    assert_eq!(
        receive_a.recv_timeout(Duration::from_secs(2)).unwrap(),
        initial
    );
    assert_eq!(
        receive_b.recv_timeout(Duration::from_secs(2)).unwrap(),
        initial
    );
    let changed = json!({"connected":true,"agents":[],"selected":"block"});
    server.publish(changed.clone());
    assert_eq!(
        receive_a.recv_timeout(Duration::from_secs(2)).unwrap(),
        changed
    );
    assert_eq!(
        receive_b.recv_timeout(Duration::from_secs(2)).unwrap(),
        changed
    );
    let requester = std::thread::spawn({
        let path = path.clone();
        move || request_at(&path, json!({"command":"inspect"})).unwrap()
    });
    let request = commands.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(request.command["command"], "inspect");
    request
        .response
        .send(json!({"ok":true,"result":initial}))
        .unwrap();
    assert_eq!(requester.join().unwrap(), initial);
    drop(a);
    server.publish(initial.clone());
    assert_eq!(
        receive_b.recv_timeout(Duration::from_secs(2)).unwrap(),
        initial
    );
    drop(b);
    drop(server);
    assert!(!path.exists());
}

#[test]
fn history_is_private_atomic_and_skips_unchanged_writes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("history/data.json");
    let model = Model::new(Some("session"));
    let mut history = History::at(path.clone());
    history.save(&model);
    let before = fs::metadata(&path).unwrap();
    assert_eq!(before.permissions().mode() & 0o777, 0o600);
    history.save(&model);
    assert_eq!(fs::metadata(&path).unwrap().ino(), before.ino());
    let mut restored = Model::default();
    history.load(&mut restored);
    assert_eq!(restored.tracking(), model.tracking());
    fs::write(&path, b"{invalid").unwrap();
    let before = restored.tracking();
    history.load(&mut restored);
    assert_eq!(restored.tracking(), before);
}

fn navigation_service(agents: &[&str]) -> Service {
    let windows: Vec<_> = agents
        .iter()
        .map(|b| json!({"window_id":format!("w-{b}"),"focused_block_id":b,"layers":[{"blocks":[{"block_id":b,"label":"shell"}]}]}))
        .collect();
    let mut model = Model::new(Some("s"));
    model.apply(&json!({"type":"session","view":{"session_id":"s","revision":1,"active_window_id":format!("w-{}", agents[0]),"windows":windows}}));
    for b in agents {
        model.apply(
            &json!({"type":"block","session_id":"s","block_id":b,"info":{
                "process":{"foreground":{"name":"opencode"}},
                "status":{"records":[{"app":"opencode","state":"idle"}]}
            }}),
        );
    }
    Service {
        model,
        visibilities: BTreeMap::new(),
        stopped: false,
        session: "s".into(),
        client: "test".into(),
        rex: Rex {
            path: "/not-used".into(),
        },
        navigation: BTreeMap::new(),
        font_scales: BTreeMap::new(),
    }
}

fn resolve(service: &mut Service, command: &str, block: Option<&str>) -> String {
    let result = service
        .command(&json!({"command":command,"session":"s","block":block}))
        .unwrap();
    result["block_id"].as_str().unwrap().into()
}

#[test]
fn overlapping_presses_continue_from_the_latest_target() {
    let mut service = navigation_service(&["a", "b", "c", "d"]);
    // Rex has not yet switched tabs, so every press still reports the first pane.
    assert_eq!(resolve(&mut service, "resolve-next", Some("a")), "b");
    assert_eq!(resolve(&mut service, "resolve-next", Some("a")), "c");
    // An earlier press's tab switch lands; that pane is still behind the burst.
    assert_eq!(resolve(&mut service, "resolve-next", Some("b")), "d");
    assert_eq!(resolve(&mut service, "resolve-previous", Some("c")), "c");
    // Without a reported pane, the model's lagging focus is behind the burst too.
    assert_eq!(resolve(&mut service, "resolve-next", None), "d");
    // Once Rex catches up, the reported pane is authoritative again.
    assert_eq!(resolve(&mut service, "resolve-next", Some("d")), "a");
}

#[test]
fn overlapping_presses_wrap_between_two_agents() {
    let mut service = navigation_service(&["a", "b"]);
    assert_eq!(resolve(&mut service, "resolve-next", Some("a")), "b");
    assert_eq!(resolve(&mut service, "resolve-next", Some("a")), "a");
    assert_eq!(resolve(&mut service, "resolve-next", Some("b")), "b");
    assert_eq!(resolve(&mut service, "resolve-next", Some("b")), "a");
}

#[test]
fn panes_left_by_an_old_burst_are_reported_truthfully() {
    let mut service = navigation_service(&["a", "b", "c"]);
    assert_eq!(resolve(&mut service, "resolve-next", Some("a")), "b");
    // After the burst, returning to a pane it left navigates from that pane.
    service.navigation.get_mut("").unwrap().at -= agentodon::service::BURST;
    assert_eq!(resolve(&mut service, "resolve-next", Some("a")), "b");
    // A pane outside the burst is never treated as stale.
    assert_eq!(resolve(&mut service, "resolve-next", Some("c")), "a");
}

#[test]
fn visibility_commands_do_not_change_the_agent_model_or_other_sessions() {
    let directory = tempfile::tempdir().unwrap();
    let mut visibilities = BTreeMap::new();
    for sid in ["a", "b"] {
        visibilities.insert(
            sid.into(),
            Sidebars::at(directory.path().join(sid), None).unwrap(),
        );
    }
    let mut service = Service {
        model: Model::new(Some("a")),
        visibilities,
        stopped: false,
        session: "a".into(),
        client: "test".into(),
        rex: Rex {
            path: "/not-used".into(),
        },
        navigation: BTreeMap::new(),
        font_scales: BTreeMap::new(),
    };
    let before = service.model.snapshot(None);
    assert_eq!(
        service
            .command(&json!({"command":"toggle","session":"a"}))
            .unwrap(),
        json!({"visible":true})
    );
    assert!(!service.visibilities["b"].default_visible());
    assert!(!service.stopped);
    assert_eq!(service.model.snapshot(None), before);
    assert!(service.command(&json!({"command":"toggle"})).is_err());
    assert!(
        service
            .command(&json!({"command":"toggle","session":"other"}))
            .is_err()
    );
    assert!(service.command(&json!({"command":"resolve-next"})).is_err());
    assert_eq!(
        service
            .command(&json!({"command":"resolve-next","session":"a"}))
            .unwrap(),
        json!(null)
    );
    assert_eq!(
        service
            .command(&json!({"command":"next","session":"a"}))
            .unwrap(),
        json!({"block_id":null})
    );
    assert!(service.command(&json!({"command":"bogus"})).is_err());
    assert!(
        Sidebars::at(directory.path().join("a"), None)
            .unwrap()
            .default_visible()
    );
}

#[test]
fn cli_context_resolves_only_a_unique_app() {
    let mut clients = json!([{"client_id":"app","info":{"kind":"app","label":"Mac"}},{"client_id":"cli","info":{"kind":"cli"}}]);
    assert_eq!(resolve_client(&clients, Some("cli")).unwrap(), "Mac");
    assert_eq!(resolve_client(&clients, Some("Mac")).unwrap(), "Mac");
    assert_eq!(resolve_client(&clients, Some("app")).unwrap(), "Mac");
    assert!(resolve_client(&clients, Some("typo")).is_err());
    clients
        .as_array_mut()
        .unwrap()
        .push(json!({"client_id":"other","info":{"kind":"app"}}));
    assert!(resolve_client(&clients, Some("cli")).is_err());
}

#[test]
fn restarted_app_keeps_its_label_and_unlabeled_apps_use_their_id() {
    // A restarted app gets a new ID while its predecessor waits to reconnect.
    let clients = json!([
        {"client_id":"client:old","connection_state":"disconnected","info":{"kind":"app","label":"Mac"}},
        {"client_id":"client:new","connection_state":"connected","info":{"kind":"app","label":"Mac"}},
        {"client_id":"client:cli","connection_state":"connected","info":{"kind":"cli"}}
    ]);
    assert_eq!(resolve_client(&clients, Some("client:cli")).unwrap(), "Mac");
    assert_eq!(resolve_client(&clients, None).unwrap(), "Mac");
    assert!(resolve_client(&clients, Some("client:old")).is_err());
    let unlabeled = json!([{"client_id":"client:app","info":{"kind":"app"}}]);
    assert_eq!(resolve_client(&unlabeled, None).unwrap(), "client:app");
}

#[test]
fn subprocess_requests_are_bounded_and_capture_both_output_streams() {
    let result = process::output(
        Command::new("sh").args(["-c", "echo output; echo error >&2"]),
        Duration::from_secs(2),
    )
    .unwrap();
    assert!(result.status.success());
    assert_eq!(result.stdout, b"output\n");
    assert_eq!(result.stderr, b"error\n");
    assert!(process::output(Command::new("sleep").arg("2"), Duration::from_millis(20)).is_err());
}

#[test]
fn navigation_crosses_sessions_in_workspace_order() {
    let mut service = navigation_service(&["a", "b"]);
    // Session "t" (workspace "Beta") sorts after "s" (workspace "Alpha").
    service.model.apply(&json!({"type":"session","view":{"session_id":"s","label":"Alpha","revision":2,"active_window_id":"w-a","windows":[
        {"window_id":"w-a","focused_block_id":"a","layers":[{"blocks":[{"block_id":"a","label":"shell"}]}]},
        {"window_id":"w-b","focused_block_id":"b","layers":[{"blocks":[{"block_id":"b","label":"shell"}]}]},
        {"window_id":"w-shell","focused_block_id":"plain","layers":[{"blocks":[{"block_id":"plain","label":"shell"}]}]}
    ]}}));
    service.model.apply(&json!({"type":"session","view":{"session_id":"t","label":"Beta","revision":1,"active_window_id":"w-c","windows":[
        {"window_id":"w-c","focused_block_id":"c","layers":[{"blocks":[{"block_id":"c","label":"shell"}]}]}
    ]}}));
    service.model.apply(
        &json!({"type":"block","session_id":"t","block_id":"c","info":{
            "process":{"foreground":{"name":"opencode"}},
            "status":{"records":[{"app":"opencode","state":"idle"}]}
        }}),
    );
    let resolve_in = |service: &mut Service, command: &str, session: &str, block: &str| {
        service
            .command(&json!({"command":command,"session":session,"block":block}))
            .unwrap()
    };
    let next = resolve_in(&mut service, "resolve-next", "s", "b");
    assert_eq!(
        (next["session_id"].as_str(), next["block_id"].as_str()),
        (Some("t"), Some("c"))
    );
    // Wrapping from the last session returns to the first.
    service.navigation.clear();
    assert_eq!(
        resolve_in(&mut service, "resolve-next", "t", "c")["block_id"],
        "a"
    );
    service.navigation.clear();
    assert_eq!(
        resolve_in(&mut service, "resolve-previous", "s", "a")["block_id"],
        "c"
    );
    // From a pane that isn't an agent, the session's own agents come first.
    service.navigation.clear();
    assert_eq!(
        resolve_in(&mut service, "resolve-next", "t", "plain")["block_id"],
        "c"
    );
    service.navigation.clear();
    assert_eq!(
        resolve_in(&mut service, "resolve-previous", "s", "plain")["block_id"],
        "b"
    );
}
