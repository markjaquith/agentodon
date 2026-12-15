use agentodon::{
    model::{Agent, State, scope_snapshot},
    picker::{self, Cache},
    ui,
};
use serde_json::{Value, json};

fn snapshot() -> Value {
    let agents: Vec<_> = [
        ("1", State::Done),
        ("2", State::Working),
        ("3", State::Blocked),
        ("4", State::Idle),
    ]
    .into_iter()
    .map(|(id, state)| Agent {
        session_id: "s".into(),
        window_id: "w".into(),
        block_id: id.into(),
        workspace: "Project".into(),
        tab: format!("Task {id}"),
        process: "pi".into(),
        state,
        pane: String::new(),
    })
    .collect();
    json!({"connected":true,"agents":agents,"state_changes":{"1":2,"2":4,"3":9}})
}
#[test]
fn attention_is_done_and_blocked_sorted_by_recency() {
    let snapshot = snapshot();
    let rows = picker::rows(&snapshot, "attention", &ui::palette(), Some("s")).unwrap();
    assert_eq!(
        rows.lines()
            .map(|l| l.rsplit('\t').next().unwrap())
            .collect::<Vec<_>>(),
        ["3", "1"]
    );
    assert_eq!(
        picker::rows(&snapshot, "working", &ui::palette(), Some("s"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_eq!(
        picker::rows(&snapshot, "all", &ui::palette(), Some("s"))
            .unwrap()
            .lines()
            .count(),
        4
    );
    assert!(picker::rows(&snapshot, "bogus", &ui::palette(), Some("s")).is_err());
    assert_eq!(picker::initial_view(&snapshot), "attention");
    let mut working = snapshot.clone();
    working["agents"]
        .as_array_mut()
        .unwrap()
        .retain(|a| a["state"] == "working");
    assert_eq!(picker::initial_view(&working), "working");
    assert_eq!(picker::initial_view(&json!({})), "all");
}
#[test]
fn cache_cycles_views_and_periodic_refresh_never_fetches_rex_or_service() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache {
        directory: dir.path().into(),
    };
    cache
        .initialize(snapshot(), "not-a-service", Some("s"))
        .unwrap();
    assert_eq!(cache.read("meta").unwrap()["active"], "attention");
    assert!(cache.action("next", 0).unwrap().contains("header-working"));
    assert!(cache.action("next", 0).unwrap().contains("header-all"));
    assert!(
        cache
            .action("next", 0)
            .unwrap()
            .contains("header-attention")
    );
    assert!(cache.action("previous", 0).unwrap().contains("header-all"));
    assert!(cache.action("periodic", 1500).unwrap().is_empty());
    let mut snapshot = snapshot();
    snapshot["agents"][0]["tab"] = json!("Renamed");
    cache.update(&snapshot, false).unwrap();
    assert!(cache.action("periodic", 10).unwrap().is_empty());
    assert!(!cache.action("periodic", 1500).unwrap().is_empty());
    assert!(cache.action("periodic", 1500).unwrap().is_empty());
    assert!(cache.action("bogus", 0).is_err());
}
#[test]
fn cache_preserves_partial_disconnect_and_lists_agents_from_every_session() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache {
        directory: dir.path().into(),
    };
    let mut snapshot = snapshot();
    snapshot["agents"][0]["session_id"] = json!("foreign");
    snapshot["agents"][0]["workspace"] = json!("Elsewhere");
    cache.initialize(snapshot, "test", Some("s")).unwrap();
    assert_eq!(
        cache.read("snapshot").unwrap()["agents"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    // The picker's own session comes first; other sessions name their workspace.
    let all = std::fs::read_to_string(dir.path().join("all")).unwrap();
    let lines: Vec<_> = all.lines().collect();
    assert_eq!(lines.len(), 4);
    assert!(lines[3].ends_with("\t1") && lines[3].contains(" · Elsewhere"));
    assert!(!lines[..3].iter().any(|l| l.contains("Project")));
    cache.update(&json!({"connected":false}), false).unwrap();
    assert_eq!(
        cache.read("snapshot").unwrap()["agents"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert!(
        std::fs::read_to_string(dir.path().join("header-all"))
            .unwrap()
            .contains("disconnected")
    );
    assert!(picker::header("all", true).contains("Attention"));
    assert!(!picker::header("all", true).contains("disconnected"));
}
#[test]
fn geometry_is_centered_capped_and_handles_tiny_dimensions() {
    for (count, columns, rows) in [
        (0, 100.0, 30.0),
        (10, 200.0, 100.0),
        (1000, 1.0, 1.0),
        (0, 0.0, 0.0),
    ] {
        let [x, y, w, h] = picker::popup_bounds(count, columns, rows);
        assert!(w > 0.0 && w <= 0.94 && h > 0.0 && h <= 0.92);
        assert!((x - (1.0 - w) / 2.0).abs() < 1e-9 && (y - (1.0 - h) / 2.0).abs() < 1e-9);
    }
    let layout = json!({"split":{"before":{"block_id":"a","rect":[0,0,0.2,1]},"after":{"split":{"before":{"block_id":"b","rect":[0.2,0,0.8,0.5]},"after":{"block_id":"c"}}}}});
    assert_eq!(
        picker::layout_rect(&layout, "b"),
        Some([0.2, 0.0, 0.8, 0.5])
    );
    assert_eq!(
        picker::layout_rect(&layout, "c"),
        Some([0.0, 0.0, 1.0, 1.0])
    );
    assert_eq!(picker::layout_rect(&layout, "missing"), None);
}
#[test]
fn labels_cannot_inject_ansi_tabs_or_newlines() {
    let mut snapshot = snapshot();
    snapshot["agents"][0]["tab"] = json!("evil\x1b[31m\t\nname");
    snapshot["agents"][0]["process"] = json!("pi\t\n");
    let rows = picker::rows(&snapshot, "all", &ui::palette(), Some("s")).unwrap();
    assert_eq!(rows.lines().count(), 4);
    for line in rows.lines() {
        assert_eq!(line.split('\t').count(), 4);
    }
    assert!(!rows.contains("\x1b[31m"));
    assert_eq!(scope_snapshot(snapshot, Some("other"))["agents"], json!([]));
}

#[test]
fn picker_is_dismissed_only_when_the_user_switches_to_another_tab() {
    let active = |window: Option<&str>| json!({"active_windows":{"s":window,"other":"x"}});
    let mut last = None;
    // A stale first snapshot (taken before the switch to the picker's tab) is not a switch.
    assert!(!picker::left_picker_tab(
        &active(Some("a")),
        "s",
        "p",
        &mut last
    ));
    assert!(!picker::left_picker_tab(
        &active(Some("p")),
        "s",
        "p",
        &mut last
    ));
    assert!(!picker::left_picker_tab(
        &active(Some("p")),
        "s",
        "p",
        &mut last
    ));
    // Missing or unrelated data never dismisses.
    assert!(!picker::left_picker_tab(&active(None), "s", "p", &mut last));
    assert!(!picker::left_picker_tab(&json!({}), "s", "p", &mut last));
    assert!(picker::left_picker_tab(
        &active(Some("b")),
        "s",
        "p",
        &mut last
    ));
}
