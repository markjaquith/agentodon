use agentodon::sidebars::{
    Catalog, Definition, Kind, Operation, Renderer, Sidebars, parse_catalog,
};
use serde_json::json;

fn custom(id: &str, exclusive: Option<&str>) -> Definition {
    Definition {
        id: id.into(),
        title: id.into(),
        kind: Kind::Command,
        command: vec!["/bin/cat".into()],
        exclusive: exclusive.map(str::to_owned),
        visible: false,
        ..Definition::agents()
    }
}
#[test]
fn graphics_is_opt_in_and_only_for_agents() {
    let default = Catalog::default();
    assert_eq!(default.bars[0].renderer, Renderer::Text);
    assert!(
        serde_json::to_value(default).unwrap()["bars"][0]
            .get("renderer")
            .is_none()
    );
    let configured = parse_catalog(
        &json!({"bars":[{"id":"agents","title":"Agents","kind":"agents","renderer":"graphics"}]}),
    )
    .unwrap();
    assert_eq!(configured.bars[0].renderer, Renderer::Graphics);
    let mut files = custom("files", None);
    files.renderer = Renderer::Graphics;
    assert!(Catalog { bars: vec![files] }.validate().is_err());
}
#[test]
fn coexist_replacement_and_default_target_are_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = Sidebars::at(dir.path().join("state"), Some(false)).unwrap();
    state
        .configure(Catalog {
            bars: vec![Definition::agents(), custom("files", None)],
        })
        .unwrap();
    state.set(Some("agents"), Operation::Show).unwrap();
    state.set(Some("files"), Operation::Show).unwrap();
    assert!(state.visible("agents") && state.visible("files"));
    state
        .configure(Catalog {
            bars: vec![custom("files", None)],
        })
        .unwrap();
    assert_eq!(state.catalog.default_id(), "files");
    assert!(!state.visibility().contains_key("agents"));
    state.set(None, Operation::Hide).unwrap();
    assert!(!state.visible("files"));
    state.set(None, Operation::Toggle).unwrap();
    assert!(state.visible("files"));
}
#[test]
fn exclusive_groups_are_atomic_idempotent_and_allow_none_visible() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = Sidebars::at(dir.path().join("state"), None).unwrap();
    let mut agents = Definition::agents();
    agents.exclusive = Some("primary".into());
    state
        .configure(Catalog {
            bars: vec![
                agents,
                custom("files", Some("primary")),
                custom("logs", None),
            ],
        })
        .unwrap();
    state.set(Some("logs"), Operation::Show).unwrap();
    state.set(Some("files"), Operation::Show).unwrap();
    assert!(!state.visible("agents") && state.visible("files") && state.visible("logs"));
    state.set(Some("files"), Operation::Show).unwrap();
    assert!(state.visible("files"));
    state.set(Some("files"), Operation::Toggle).unwrap();
    assert!(!state.visible("agents") && !state.visible("files") && state.visible("logs"));
    let restored = Sidebars::at(dir.path().join("state"), None).unwrap();
    assert_eq!(restored.visibility(), state.visibility());
}
#[test]
fn invalid_catalogs_and_unknown_ids_leave_state_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = Sidebars::at(dir.path().join("state"), None).unwrap();
    let before = state.visibility().clone();
    assert!(state.set(Some("typo"), Operation::Show).is_err());
    assert_eq!(*state.visibility(), before);
    assert!(!dir.path().join("state").exists());
    for value in [
        json!({"bars":[]}),
        json!({"bars":[{"id":"../bad","title":"Bad","command":["cat"]}]}),
        json!({"bars":[{"id":"a","title":"A","command":"cat"}]}),
        json!({"bars":[{"id":"a","title":"A","command":["cat"],"typo":true}]}),
    ] {
        assert!(parse_catalog(&value).is_err());
    }
    let a = custom("a", Some("primary"));
    let mut b = custom("b", Some("primary"));
    let mut a = a;
    a.visible = true;
    b.visible = true;
    assert!(state.configure(Catalog { bars: vec![a, b] }).is_err());
    assert_eq!(*state.visibility(), before);
}
#[test]
fn persistence_failure_does_not_half_apply_an_exclusive_switch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    let mut state = Sidebars::at(path.clone(), None).unwrap();
    let mut agents = Definition::agents();
    agents.exclusive = Some("primary".into());
    state
        .configure(Catalog {
            bars: vec![agents, custom("files", Some("primary"))],
        })
        .unwrap();
    let before = state.visibility().clone();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(state.set(Some("files"), Operation::Show).is_err());
    assert_eq!(*state.visibility(), before);
}

#[test]
fn sessions_do_not_share_exclusive_selection() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = Sidebars::at(dir.path().join("a"), None).unwrap();
    let mut b = Sidebars::at(dir.path().join("b"), None).unwrap();
    let mut agents = Definition::agents();
    agents.exclusive = Some("primary".into());
    let catalog = Catalog {
        bars: vec![agents, custom("files", Some("primary"))],
    };
    a.configure(catalog.clone()).unwrap();
    b.configure(catalog).unwrap();
    assert!(!a.default_visible() && !b.default_visible());
    b.set(None, Operation::Toggle).unwrap();
    a.set(Some("files"), Operation::Show).unwrap();
    assert!(a.visible("files") && !a.visible("agents"));
    assert!(!b.visible("files") && b.visible("agents"));
}
#[test]
fn leaving_a_tab_returns_its_focus_from_a_return_bar() {
    use agentodon::sidebars::{Focus, return_target};
    let view = |focused: &str| {
        json!({"active_window_id":"origin","windows":[{"window_id":"origin","focused_block_id":focused,"layers":[
            {"kind":"tiled","layout":{"split":{"before":{"block_id":"bar"},"after":{"split":{"before":{"block_id":"first"},"after":{"block_id":"second"}}}}},
             "blocks":[{"block_id":"bar","label":"Agents"},{"block_id":"second","label":"shell"},{"block_id":"first","label":"shell"},{"block_id":"files","label":"Agentodon sidebar:files"}]},
            {"kind":"floating","blocks":[{"block_id":"picker","label":"Agents"}]}]}]})
    };
    let mut files = custom("files", None);
    files.focus = Focus::Retain;
    let catalog = Catalog {
        bars: vec![Definition::agents(), files],
    };
    let target = |focused, destination, remembered| {
        return_target(&view(focused), &catalog, destination, remembered)
    };
    // Unknown origin: the first work pane in layout order, not in block-list order.
    assert_eq!(target("bar", "elsewhere", None).as_deref(), Some("first"));
    assert_eq!(
        target("bar", "elsewhere", Some("second")).as_deref(),
        Some("second")
    );
    // A remembered pane that has since closed is ignored.
    assert_eq!(
        target("bar", "elsewhere", Some("gone")).as_deref(),
        Some("first")
    );
    // Same tab: the destination focus itself leaves the bar.
    assert_eq!(target("bar", "origin", None), None);
    // Work focus, a retain-focus bar, and the floating picker are left alone.
    assert_eq!(target("second", "elsewhere", None), None);
    assert_eq!(target("files", "elsewhere", None), None);
    assert_eq!(target("picker", "elsewhere", None), None);
}
