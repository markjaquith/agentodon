use agentodon::process;
use std::{path::Path, process::Command, time::Duration};

fn run(name: &str, resource: &str) -> Option<String> {
    let Some(lua) = process::which("luajit").or_else(|| process::which("lua")) else {
        eprintln!("Skipping Lua tests: install Lua or LuaJIT");
        return None;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = process::output(
        Command::new(lua)
            .arg(root.join(format!("tests/lua/{name}.lua")))
            .arg(root.join(format!("src/agentodon/{resource}.lua"))),
        Duration::from_secs(10),
    )
    .unwrap();
    assert!(
        output.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}
#[test]
fn autostart_snapshots_then_handles_restore_events_without_polling() {
    run("autostart", "autostart");
}
#[test]
fn automatic_tab_titles_respect_focus_and_manual_names() {
    run("titles", "titles");
}
#[test]
fn sidebar_layout_regressions() {
    run("sidebar", "sidebar");
}
#[test]
fn declarative_sidebar_api() {
    run("api", "actions");
}
#[test]
fn rex_keyboard_binding_regressions() {
    run("bindings", "actions");
}
#[test]
fn rex_stream_attaches_before_snapshots() {
    if let Some(output) = run("stream", "stream") {
        assert_eq!(
            output.lines().take(4).collect::<Vec<_>>(),
            ["reset", "session", "session", "ready"]
        );
    }
}
