use agentodon::model::{Model, agent_name, clean, scope_snapshot};
use serde_json::{Value, json};

// Captured from the original Python ModelTests/CompletionTests before migration.
// Every operation includes its complete expected projection and persisted history.
#[test]
fn matches_original_model_histories() {
    for (case_index, line) in include_str!("fixtures/model.jsonl").lines().enumerate() {
        let case: Value = serde_json::from_str(line).unwrap();
        let mut model = Model::new(case["session"].as_str());
        for (step_index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let args = &step["args"];
            match step["method"].as_str().unwrap() {
                "apply" => model.apply(&args[0]),
                "view_agent" => {
                    model.view_agent(args[0].as_str().unwrap(), args[1].as_str().unwrap())
                }
                "restore_tracking" => model.restore_tracking(&args[0]).unwrap(),
                "navigate" => {
                    let result = model.navigate(
                        args[0].as_i64().unwrap() as i32,
                        args[1].as_str(),
                        args[2].as_str(),
                    );
                    assert_eq!(
                        serde_json::to_value(result).unwrap(),
                        step["result"],
                        "case {case_index} step {step_index}: navigation"
                    );
                }
                method => panic!("Unknown fixture method {method}"),
            }
            // active_windows postdates the Python fixtures; it is covered separately.
            let mut snapshot = model.snapshot(None);
            snapshot.as_object_mut().unwrap().remove("active_windows");
            assert_eq!(
                snapshot, step["snapshot"],
                "case {case_index} step {step_index}: snapshot"
            );
            assert_eq!(
                model.tracking(),
                step["tracking"],
                "case {case_index} step {step_index}: history"
            );
        }
    }
}

#[test]
fn invalid_history_does_not_partially_mutate_model() {
    let mut model = Model::new(Some("session"));
    let before = model.tracking();
    for invalid in [
        json!(null),
        json!([]),
        json!({"version":1}),
        json!({"version":1,"sequence":2,"agents":[{"session_id":"s","block_id":"b","process":"pi","reported":[],"state":"done","unviewed":true,"sequence":1}]}),
    ] {
        assert!(model.restore_tracking(&invalid).is_err());
        assert_eq!(model.tracking(), before);
    }
}

#[test]
fn identity_and_control_sanitizing() {
    assert_eq!(
        agent_name("/lib/node_modules/@mariozechner/pi-coding-agent/dist/cli.js").as_deref(),
        Some("pi")
    );
    assert_eq!(agent_name("/projects/opencode/server.js"), None);
    assert_eq!(clean("a\x1b\t\n工作\u{200b}"), "a工作");
    assert_eq!(clean("\u{f418} CAN-2073"), "\u{f418} CAN-2073");
}

#[test]
fn scoping_never_leaks_foreign_selection_or_recency() {
    let snapshot = json!({"agents":[{"session_id":"a","block_id":"1"},{"session_id":"b","block_id":"2"}],"selected":"2","session_selections":{"a":"1","b":"2"},"state_changes":{"1":3,"2":4}});
    let scoped = scope_snapshot(snapshot, Some("a"));
    assert_eq!(scoped["selected"], "1");
    assert_eq!(scoped["agents"].as_array().unwrap().len(), 1);
    assert_eq!(scoped["state_changes"], json!({"1":3}));
}

#[test]
fn snapshot_reports_each_sessions_active_tab() {
    let mut model = Model::new(Some("s"));
    model.apply(&json!({"type":"session","view":{"session_id":"s","revision":1,"active_window_id":"w1","windows":[]}}));
    model.apply(&json!({"type":"session","view":{"session_id":"t","revision":1,"active_window_id":"w2","windows":[]}}));
    assert_eq!(
        model.snapshot(Some("s"))["active_windows"],
        json!({"s":"w1","t":"w2"})
    );
    model.apply(&json!({"type":"session","view":{"session_id":"s","revision":2,"active_window_id":"w3","windows":[]}}));
    assert_eq!(model.snapshot(None)["active_windows"]["s"], "w3");
}
#[test]
fn custom_sidebar_programs_never_become_agents_or_tab_title_sources() {
    let mut model = Model::new(Some("s"));
    model.apply(&json!({"type":"session","view":{"session_id":"s","active_window_id":"w","windows":[{"window_id":"w","focused_block_id":"custom","layers":[{"blocks":[{"block_id":"custom","label":"Agentodon sidebar:files"}]}]}]}}));
    model.apply(&json!({"type":"block","session_id":"s","block_id":"custom","info":{"process":{"foreground":{"name":"opencode"}},"status":{"records":[{"app":"opencode","state":"working"}]}}}));
    assert!(model.entries(None).is_empty());
    assert!(model.selected.is_none());
}
#[test]
fn terminal_titles_strip_agent_prefixes_only_when_nonempty() {
    for (title, expected) in [
        ("π - agentodon", "agentodon"),
        ("π - 工作", "工作"),
        ("OC | Focus bug", "Focus bug"),
        ("π - ", "π - "),
        ("π -   ", "π -   "),
        ("OC | ", "OC | "),
        ("Plain title", "Plain title"),
        ("Keep π - inside", "Keep π - inside"),
    ] {
        let mut model = Model::new(Some("s"));
        model.apply(&json!({"type":"session","view":{"session_id":"s","active_window_id":"w","windows":[{"window_id":"w","focused_block_id":"b","layers":[{"blocks":[{"block_id":"b","label":"shell"}]}]}]}}));
        model.apply(
            &json!({"type":"block","session_id":"s","block_id":"b","info":{
                "process":{"foreground":{"name":"pi"}},
                "status":{"records":[{"app":"pi","state":"idle"}]},
                "title":{"title":title}
            }}),
        );
        assert_eq!(model.entries(Some("s"))[0].title(), expected, "{title:?}");
    }
}

#[test]
fn agents_in_an_unnamed_tab_keep_their_own_titles() {
    let mut model = Model::new(Some("s"));
    let view = |focused: &str| {
        json!({"type":"session","view":{"session_id":"s","label":"Work","revision":1,"active_window_id":"window:00000000","windows":[{"window_id":"window:00000000","label":"Window 00000000","focused_block_id":focused,"layers":[{"blocks":[
            {"block_id":"bar","label":"Agents"},{"block_id":"one","label":"shell"},{"block_id":"two","label":"shell"},{"block_id":"three","label":"shell"},{"block_id":"four","label":"shell"}]}]}]}})
    };
    model.apply(&view("one"));
    for (block, title) in [
        ("one", "OC | Focus bug"),
        ("two", "OC | Key chords"),
        ("three", "OC | New session"),
        ("four", "OC | New session"),
    ] {
        model.apply(
            &json!({"type":"block","session_id":"s","block_id":block,"info":{
            "process":{"foreground":{"name":"opencode"}},
            "status":{"records":[{"app":"opencode","state":"idle"}]},
            "title":{"title":title}}}),
        );
    }
    let titles = |model: &Model| {
        model
            .entries(Some("s"))
            .iter()
            .map(|a| a.title())
            .collect::<Vec<_>>()
    };
    let expected = [
        "Focus bug",
        "Key chords",
        "New session · Pane 3",
        "New session · Pane 4",
    ];
    assert_eq!(titles(&model), expected);
    // Moving focus between the panes does not rename them.
    let mut second = view("two");
    second["view"]["revision"] = json!(2);
    model.apply(&second);
    assert_eq!(titles(&model), expected);
    second["view"]["windows"][0]["label"] = json!("Key chords");
    second["view"]["windows"][0]["agentodon_auto_title"] = json!(true);
    model.apply(&second);
    assert_eq!(titles(&model), expected);
}
