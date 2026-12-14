//! Embed Lua so the installed executable is independent of the source checkout.
use crate::state;
use anyhow::Result;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

const FILES: &[(&str, &str)] = &[
    ("autostart.lua", include_str!("agentodon/autostart.lua")),
    ("bar-api.lua", include_str!("agentodon/bar-api.lua")),
    ("actions.lua", include_str!("agentodon/actions.lua")),
    ("layout.lua", include_str!("agentodon/layout.lua")),
    ("sidebar.lua", include_str!("agentodon/sidebar.lua")),
    ("stream.lua", include_str!("agentodon/stream.lua")),
    ("titles.lua", include_str!("agentodon/titles.lua")),
];
pub fn directory() -> Result<PathBuf> {
    let mut hash = Sha256::new();
    for (name, data) in FILES {
        hash.update(name);
        hash.update(data);
    }
    let key = format!("{:x}", hash.finalize());
    let directory = state::root()?.join("resources").join(&key[..16]);
    state::private_dir(&directory)?;
    for (name, contents) in FILES {
        let path = directory.join(name);
        if std::fs::read(&path).ok().as_deref() != Some(contents.as_bytes()) {
            state::atomic_write(&path, contents.as_bytes(), 0o600)?;
        }
    }
    Ok(directory)
}
