use agentodon::autostart::plist;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

#[test]
fn event_listener_coalesces_duplicates_rechecks_on_reload_and_bounds_failures() {
    for fail in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let rex = root.join("rex");
        fs::write(
            &rex,
            r##"#!/bin/sh
if [ "$1" = --autostart=false ]; then shift; fi
case "$1" in
do)
  i=0
  while [ "$i" -lt 8 ]; do printf '%s\n' '{"client":"client:app","session":"s"}'; i=$((i+1)); done
  printf '%s\n' '{"reset":true}' '{"client":"client:app","session":"s"}'
  ;;
-C)
  printf '%s\n' "$*" >> "$AD_LOG"
  if [ "$AD_FAIL" = true ]; then echo 'app not ready' >&2; exit 1; fi
  printf '%s\n' '{"enabled":false}'
  ;;
*) echo 'unexpected Rex call' >&2; exit 1 ;;
esac
"##,
        )
        .unwrap();
        fs::set_permissions(&rex, fs::Permissions::from_mode(0o755)).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_agentodon"))
            .arg("autostart")
            .env("AGENTODON_REX", rex)
            .env("AGENTODON_STATE_DIR", root.join("state"))
            .env("AD_LOG", root.join("calls"))
            .env("AD_FAIL", fail.to_string())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let calls = fs::read_to_string(root.join("calls")).unwrap();
        assert_eq!(calls.lines().count(), if fail { 4 } else { 2 });
        assert!(
            calls
                .lines()
                .all(|line| line == "-C client:app do agentodon_autostart_config --json")
        );
    }
}

#[test]
fn launch_agent_uses_absolute_paths_and_escapes_xml() {
    let value = plist(
        Path::new("/Applications/A & B/agentodon"),
        Path::new("/Rex App/rex"),
        Path::new("/state/<private>"),
        "/bin:/opt/a'b",
    );
    assert!(value.contains("/Applications/A &amp; B/agentodon"));
    assert!(value.contains("/state/&lt;private&gt;"));
    assert!(value.contains("/bin:/opt/a&apos;b"));
    assert!(value.contains("<string>/Rex App/rex</string>"));
    assert!(value.contains("<string>autostart</string>"));
    assert!(value.contains("<key>ThrottleInterval</key><integer>10</integer>"));
}

#[test]
#[cfg(target_os = "macos")]
fn setup_installs_idempotently_and_unsetup_removes_only_managed_login_service() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let launchctl = bin.join("launchctl");
    fs::write(&launchctl, "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/launchctl-calls\"\ncase \"$1\" in\nprint) test -f \"$HOME/loaded\" ;;\nbootstrap) touch \"$HOME/loaded\" ;;\nbootout) rm -f \"$HOME/loaded\" ;;\nesac\n").unwrap();
    fs::set_permissions(&launchctl, fs::Permissions::from_mode(0o755)).unwrap();
    let rex = bin.join("rex");
    fs::write(&rex, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&rex, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let run = |command: &str, extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_agentodon"))
            .arg(command)
            .args(["--config-dir"])
            .arg(root.join("rex"))
            .args(extra)
            .env("HOME", root)
            .env("PATH", &path)
            .env("AGENTODON_REX", &rex)
            .env("AGENTODON_STATE_DIR", root.join("state"))
            .output()
            .unwrap()
    };
    let agent = root.join("Library/LaunchAgents/com.agentodon.autostart.plist");
    assert!(run("setup", &["--no-reload"]).status.success());
    assert!(!agent.exists() && !root.join("launchctl-calls").exists());
    for _ in 0..2 {
        let result = run("setup", &[]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    assert!(agent.exists());
    let calls = fs::read_to_string(root.join("launchctl-calls")).unwrap();
    assert_eq!(
        calls
            .lines()
            .filter(|line| line.starts_with("bootstrap "))
            .count(),
        1
    );
    assert!(run("unsetup", &[]).status.success());
    assert!(!agent.exists() && !root.join("loaded").exists());
    fs::write(&agent, "unrelated settings").unwrap();
    assert!(!run("setup", &[]).status.success());
    assert_eq!(fs::read_to_string(agent).unwrap(), "unrelated settings");
}
