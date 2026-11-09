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
    };
    let before = service.model.snapshot(None);
    assert_eq!(
        service
            .command(&json!({"command":"toggle","session":"a"}))
            .unwrap(),
        json!({"visible":false})
    );
    assert!(service.visibilities["b"].default_visible());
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
        !Sidebars::at(directory.path().join("a"), None)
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
