//! Compatible on-disk state, written privately and atomically.
use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub fn home() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}
pub fn private_dir(path: &Path) -> Result<()> {
    if !path.exists() {
        fs::create_dir_all(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
pub fn root() -> Result<PathBuf> {
    let path = env::var_os("AGENTODON_STATE_DIR")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home().join(".local/state"))
                .join("agentodon")
        });
    private_dir(&path)?;
    Ok(path)
}
pub fn key(client: &str) -> String {
    format!("{:x}", Sha256::digest(client.as_bytes()))[..16].into()
}
pub fn socket_path(client: &str) -> Result<PathBuf> {
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let path = env::var_os("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(format!("agentodon-{uid}"));
    private_dir(&path)?;
    let metadata = fs::symlink_metadata(&path)?;
    ensure!(
        metadata.is_dir() && metadata.uid() == uid,
        "Agent socket directory belongs to another user or is not a directory"
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    Ok(path.join(format!("{}.sock", key(client))))
}
pub fn atomic_write(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let parent = path.parent().context("File needs a parent directory")?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}
/// Like atomic_write, but skips fsync: for scratch files that need atomic replacement
/// for concurrent readers, not durability.
pub fn replace_file(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let parent = path.parent().context("File needs a parent directory")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    file.write_all(data)?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}
pub fn write_json(path: &Path, value: &Value) -> Result<()> {
    atomic_write(
        path,
        format!("{}\n", serde_json::to_string_pretty(value)?).as_bytes(),
        0o600,
    )
}
pub fn read_json(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(
        &fs::read(path).with_context(|| format!("Read {}", path.display()))?,
    )?)
}
pub fn session_dir(session: &str) -> Result<PathBuf> {
    let path = session_path(session)?;
    private_dir(&path)?;
    Ok(path)
}
fn session_path(session: &str) -> Result<PathBuf> {
    Ok(root()?.join(session.replace(':', "-")))
}
pub fn window_titles_path(session: &str) -> Result<PathBuf> {
    Ok(session_path(session)?.join("window-titles.json"))
}
pub fn registry_path(client: &str) -> Result<PathBuf> {
    let name: String = client
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    Ok(root()?.join(format!("{name}.json")))
}
/// Apps that Agentodon previously tracked by a per-launch client ID instead of `current`.
/// Restarting the Rex app orphans these, so they are retired rather than reused.
pub fn legacy_clients(current: &str) -> Result<Vec<String>> {
    let mut clients = Vec::new();
    for entry in fs::read_dir(root()?)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if !(name.starts_with("client-") && name.ends_with(".json")) {
            continue;
        }
        let Ok(registry) = read_json(&path) else {
            continue;
        };
        // Modern unlabeled apps deliberately keep their live client ID. A
        // disconnected device is not necessarily an obsolete installation.
        if registry["coordination_api"] == 1 {
            continue;
        }
        let client = crate::model::text(&registry["client_id"]);
        if client.starts_with("client:") && client != current {
            clients.push(client.to_owned());
        }
    }
    Ok(clients)
}
pub fn history_path(client: &str) -> Result<PathBuf> {
    Ok(root()?
        .join("history")
        .join(format!("{}.json", key(client))))
}
pub fn font_scales_path(client: &str) -> Result<PathBuf> {
    Ok(root()?
        .join("font-scales")
        .join(format!("{}.json", key(client))))
}
pub fn load_registry(client: &str) -> Result<Value> {
    let path = registry_path(client)?;
    let mut value = if path.exists() {
        read_json(&path)?
    } else {
        json!({"client_id":client,"sessions":{}})
    };
    if value.get("sessions").is_none() {
        value = json!({"client_id":client,"service_pid":value["service_pid"],"sessions":{crate::model::text(&value["session_id"]):{"sidebar":value["sidebar"],"layout_pid":value["layout_pid"]}}});
    }
    Ok(value)
}
pub fn save_registry(client: &str, value: &Value) -> Result<()> {
    let mut value = value.clone();
    value["coordination_api"] = json!(1);
    write_json(&registry_path(client)?, &value)
}
pub struct Lock(File);
impl Lock {
    pub fn acquire(path: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(path)?;
        FileExt::lock_exclusive(&file)?;
        Ok(Self(file))
    }
    pub fn try_acquire(path: &Path) -> Result<Option<Self>> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(path)?;
        match FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(Self(file))),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}
pub fn lifecycle_lock(client: &str) -> Result<Lock> {
    Lock::acquire(&registry_path(client)?.with_extension("lock"))
}

pub struct Visibility {
    pub visible: bool,
    path: PathBuf,
}
impl Visibility {
    pub fn new(session: &str) -> Result<Self> {
        Self::at(session_dir(session)?.join("visibility.json"))
    }
    pub fn at(path: PathBuf) -> Result<Self> {
        let visible = if path.exists() {
            read_json(&path)?["visible"]
                .as_bool()
                .context("Invalid sidebar visibility")?
        } else {
            false
        };
        Ok(Self { visible, path })
    }
    pub fn set(&mut self, value: bool) -> Result<Value> {
        let result = json!({"visible":value});
        write_json(&self.path, &result)?;
        self.visible = value;
        Ok(result)
    }
}
pub struct History {
    pub path: PathBuf,
    last: Option<Value>,
}
impl History {
    pub fn new(client: &str) -> Result<Self> {
        Ok(Self::at(history_path(client)?))
    }
    pub fn at(path: PathBuf) -> Self {
        Self { path, last: None }
    }
    pub fn load(&mut self, model: &mut crate::model::Model) {
        if !self.path.exists() {
            return;
        }
        match read_json(&self.path).and_then(|v| model.restore_tracking(&v)) {
            Ok(()) => self.last = Some(model.tracking()),
            Err(error) => eprintln!(
                "Unable to load completion history {}: {error:#}",
                self.path.display()
            ),
        }
    }
    pub fn save(&mut self, model: &crate::model::Model) {
        let value = model.tracking();
        if self.last.as_ref() == Some(&value) {
            return;
        }
        let result = self
            .path
            .parent()
            .context("History needs parent")
            .and_then(private_dir)
            .and_then(|_| write_json(&self.path, &value));
        match result {
            Ok(()) => self.last = Some(value),
            Err(error) => eprintln!(
                "Unable to save completion history {}: {error:#}",
                self.path.display()
            ),
        }
    }
}
