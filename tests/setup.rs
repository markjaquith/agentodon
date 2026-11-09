use agentodon::setup::{BEGIN, END, HEADER, integration_text, lua_quote};
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
};

fn run(root: &Path, command: &str, extra: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_agentodon"))
        .args([command, "--config-dir"])
        .arg(root.join("rex"))
        .arg("--no-reload")
        .args(extra)
        .env("AGENTODON_STATE_DIR", root.join("state/agentodon"))
        .output()
        .unwrap()
}
#[test]
fn setup_is_idempotent_preserves_settings_and_unrelated_config() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("rex")).unwrap();
    let init = root.join("rex/init.lua");
    fs::write(&init, "-- user config\nrex.bind('cmd+x', 'mine')\n").unwrap();
    let first = run(root, "setup", &[]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let result: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(result["changed"], true);
    assert!(PathBuf::from(result["backup"].as_str().unwrap()).exists());
    assert!(
        fs::read_to_string(root.join("rex/agentodon.lua"))
            .unwrap()
            .starts_with(HEADER)
    );
    let settings = root.join("rex/agentodon-config.lua");
    fs::write(&settings, "-- custom settings\n").unwrap();
    let second: Value = serde_json::from_slice(&run(root, "setup", &[]).stdout).unwrap();
    assert_eq!(second["changed"], false);
    assert_eq!(
        fs::read_to_string(&settings).unwrap(),
        "-- custom settings\n"
    );
    assert!(run(root, "unsetup", &[]).status.success());
    assert_eq!(
        fs::read_to_string(&init).unwrap(),
        "-- user config\nrex.bind('cmd+x', 'mine')\n"
    );
    assert!(!root.join("rex/agentodon.lua").exists());
    assert!(settings.exists());
}
#[test]
fn setup_preserves_init_and_loader_symlinks_and_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("rex")).unwrap();
    let target = root.join("dotfile.lua");
    fs::write(&target, "-- dotfile\n").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    symlink(&target, root.join("rex/init.lua")).unwrap();
    assert!(run(root, "setup", &[]).status.success());
    assert!(
        fs::symlink_metadata(root.join("rex/init.lua"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o640
    );
    let loader_target = root.join("loader.lua");
    fs::rename(root.join("rex/agentodon.lua"), &loader_target).unwrap();
    symlink(&loader_target, root.join("rex/agentodon.lua")).unwrap();
    assert!(run(root, "setup", &[]).status.success());
    assert!(
        fs::symlink_metadata(root.join("rex/agentodon.lua"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}
#[test]
fn malformed_markers_and_unmanaged_loaders_are_never_overwritten() {
    for original in [
        BEGIN.to_owned(),
        END.to_owned(),
        format!("{END}\n{BEGIN}"),
        format!("{BEGIN}\n{END}\n{BEGIN}\n{END}"),
    ] {
        assert!(integration_text(&original, Path::new("/config/agentodon.lua"), false).is_err());
    }
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("rex")).unwrap();
    let loader = dir.path().join("rex/agentodon.lua");
    fs::write(&loader, "-- mine\n").unwrap();
    assert!(!run(dir.path(), "setup", &[]).status.success());
    assert_eq!(fs::read_to_string(loader).unwrap(), "-- mine\n");
    assert!(!dir.path().join("rex/init.lua").exists());
}
#[test]
fn lua_strings_escape_control_bytes_without_json_unicode_escapes() {
    assert_eq!(lua_quote("quote\"\\\n工作"), "\"quote\\\"\\\\\\010工作\"");
}
