//! Declarative sidebar definitions and atomic, session-local visibility policy.
use crate::{model::text, process, state};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub const PREFIX: &str = "Agentodon sidebar:";
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Agents,
    #[default]
    Command,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Renderer {
    #[default]
    Text,
    Graphics,
}
impl Renderer {
    fn is_text(&self) -> bool {
        *self == Self::Text
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    #[default]
    Left,
    Right,
    Top,
    Bottom,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Focus {
    #[default]
    Return,
    Retain,
}
fn default_size() -> f64 {
    0.2
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Renderer::is_text")]
    pub renderer: Renderer,
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub placement: Placement,
    #[serde(default = "default_size")]
    pub size: f64,
    #[serde(default)]
    pub focus: Focus,
    #[serde(default)]
    pub visible: bool,
    #[serde(default)]
    pub exclusive: Option<String>,
}
impl Definition {
    pub fn agents() -> Self {
        Self {
            id: "agents".into(),
            title: "Agents".into(),
            kind: Kind::Agents,
            renderer: Renderer::Text,
            command: Vec::new(),
            cwd: None,
            placement: Placement::Left,
            size: 0.2,
            focus: Focus::Return,
            visible: false,
            exclusive: None,
        }
    }
    pub fn label(&self) -> String {
        if self.kind == Kind::Agents && self.id == "agents" {
            "Agents".into()
        } else {
            format!("{PREFIX}{}", self.id)
        }
    }
    pub fn owns_label(&self, label: &str) -> bool {
        label == self.label()
            || (self.id == "agents"
                && ["Sidebar", "Sidebar slot", "Agents sidebar", "Agents"].contains(&label))
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub bars: Vec<Definition>,
}
impl Default for Catalog {
    fn default() -> Self {
        Self {
            bars: vec![Definition::agents()],
        }
    }
}
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.as_bytes()[0].is_ascii_lowercase()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}
impl Catalog {
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.bars.is_empty(), "Register at least one sidebar");
        let mut ids = BTreeSet::new();
        let mut initial_groups = BTreeSet::new();
        for bar in &self.bars {
            ensure!(
                valid_id(&bar.id),
                "Invalid sidebar id {:?}; use lowercase letters, digits, '-' or '_' (start with a letter, max 64)",
                bar.id
            );
            ensure!(ids.insert(&bar.id), "Duplicate sidebar id: {}", bar.id);
            ensure!(
                !bar.title.trim().is_empty() && !bar.title.chars().any(char::is_control),
                "Sidebar {} needs a nonempty, control-free title",
                bar.id
            );
            ensure!(
                bar.size > 0.0 && bar.size < 1.0,
                "Sidebar {} size must be between zero and one",
                bar.id
            );
            ensure!(
                bar.id != "agents" || bar.kind == Kind::Agents,
                "The 'agents' id is reserved for the Agents preset"
            );
            if bar.kind == Kind::Command {
                ensure!(
                    bar.renderer == Renderer::Text,
                    "The graphics renderer is only available for Agents"
                );
                ensure!(
                    !bar.command.is_empty() && !bar.command[0].trim().is_empty(),
                    "Sidebar {} needs an argv command",
                    bar.id
                );
            } else {
                ensure!(
                    bar.command.is_empty(),
                    "Use a custom sidebar to replace the Agents content command"
                );
            }
            ensure!(
                bar.command.iter().all(|s| !s.contains('\0')),
                "Sidebar {} command contains NUL",
                bar.id
            );
            if let Some(group) = &bar.exclusive {
                ensure!(valid_id(group), "Invalid exclusive group: {group}");
                if bar.visible {
                    ensure!(
                        initial_groups.insert(group),
                        "Only one sidebar in exclusive group '{group}' may initially be visible"
                    );
                }
            }
        }
        Ok(())
    }
    pub fn get(&self, id: &str) -> Result<&Definition> {
        self.bars
            .iter()
            .find(|b| b.id == id)
            .with_context(|| format!("Unknown sidebar: {id}"))
    }
    pub fn default_id(&self) -> &str {
        &self.bars[0].id
    }
    /// Problems that would stop a bar from running. They never block tab naming or
    /// agent tracking; only explicitly showing a broken bar fails.
    pub fn command_warnings(&self) -> Vec<String> {
        self.bars
            .iter()
            .filter_map(|bar| bar.check_command().err().map(|e| e.to_string()))
            .collect()
    }
}
impl Definition {
    pub fn check_command(&self) -> Result<()> {
        if self.kind == Kind::Command {
            let executable = &self.command[0];
            ensure!(
                if executable == "{binary}" {
                    true
                } else if executable.contains('/') {
                    process::executable(Path::new(executable))
                } else {
                    process::which(executable).is_some()
                },
                "Sidebar {} executable not found: {executable}",
                self.id
            );
        }
        if let Some(cwd) = &self.cwd {
            ensure!(
                cwd.is_absolute() && cwd.is_dir(),
                "Sidebar {} cwd must be an existing absolute directory",
                self.id
            );
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Show,
    Hide,
    Toggle,
}
impl Operation {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "show" => Ok(Self::Show),
            "hide" => Ok(Self::Hide),
            "toggle" => Ok(Self::Toggle),
            _ => anyhow::bail!("Unknown sidebar operation: {value}"),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Show => "show",
            Self::Hide => "hide",
            Self::Toggle => "toggle",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Saved {
    catalog: Catalog,
    visible: BTreeMap<String, bool>,
}
pub struct Sidebars {
    pub catalog: Catalog,
    visible: BTreeMap<String, bool>,
    has_preferences: bool,
    path: PathBuf,
}
impl Sidebars {
    pub fn load(session: &str) -> Result<Self> {
        let directory = state::session_dir(session)?;
        let path = directory.join("sidebars.json");
        if path.exists() {
            return Self::at(path, None);
        }
        let legacy = directory.join("visibility.json");
        let visible = if legacy.exists() {
            Some(
                state::read_json(&legacy)?["visible"]
                    .as_bool()
                    .context("Invalid sidebar visibility")?,
            )
        } else {
            None
        };
        Self::at(path, visible)
    }
    pub fn at(path: PathBuf, legacy_visible: Option<bool>) -> Result<Self> {
        if path.exists() {
            let saved: Saved = serde_json::from_value(state::read_json(&path)?)?;
            saved.catalog.validate()?;
            let mut result = Self {
                catalog: saved.catalog,
                visible: saved.visible,
                has_preferences: true,
                path,
            };
            result.normalize();
            Ok(result)
        } else {
            let catalog = Catalog::default();
            let agents = legacy_visible.unwrap_or(catalog.bars[0].visible);
            Ok(Self {
                catalog,
                visible: BTreeMap::from([("agents".into(), agents)]),
                has_preferences: legacy_visible.is_some(),
                path,
            })
        }
    }
    fn normalize(&mut self) {
        let mut groups = BTreeSet::new();
        let mut visible = BTreeMap::new();
        for bar in &self.catalog.bars {
            let mut value = self.visible.get(&bar.id).copied().unwrap_or(bar.visible);
            if value {
                if let Some(group) = &bar.exclusive {
                    value = groups.insert(group.clone());
                }
            }
            visible.insert(bar.id.clone(), value);
        }
        self.visible = visible;
    }
    fn save(&self, catalog: &Catalog, visible: &BTreeMap<String, bool>) -> Result<()> {
        state::write_json(&self.path, &json!({"catalog":catalog,"visible":visible}))
    }
    pub fn configure(&mut self, catalog: Catalog) -> Result<()> {
        catalog.validate()?;
        let mut next = Self {
            catalog,
            // The built-in fallback must not override an explicit initial visibility.
            visible: if self.has_preferences {
                self.visible.clone()
            } else {
                BTreeMap::new()
            },
            has_preferences: true,
            path: self.path.clone(),
        };
        next.normalize();
        next.save(&next.catalog, &next.visible)?;
        *self = next;
        Ok(())
    }
    pub fn visible(&self, id: &str) -> bool {
        self.visible.get(id).copied().unwrap_or(false)
    }
    pub fn default_visible(&self) -> bool {
        self.visible(self.catalog.default_id())
    }
    pub fn visibility(&self) -> &BTreeMap<String, bool> {
        &self.visible
    }
    pub fn set(&mut self, id: Option<&str>, operation: Operation) -> Result<Value> {
        let id = id.unwrap_or(self.catalog.default_id());
        let bar = self.catalog.get(id)?;
        let value = match operation {
            Operation::Show => true,
            Operation::Hide => false,
            Operation::Toggle => !self.visible(id),
        };
        let mut next = self.visible.clone();
        if value {
            if let Some(group) = &bar.exclusive {
                for peer in &self.catalog.bars {
                    if peer.exclusive.as_ref() == Some(group) {
                        next.insert(peer.id.clone(), false);
                    }
                }
            }
        }
        next.insert(id.into(), value);
        self.save(&self.catalog, &next)?;
        self.visible = next;
        self.has_preferences = true;
        Ok(json!({"sidebar":id,"visible":value,"sidebars":self.visible}))
    }
    pub fn inspect(&self) -> Value {
        json!(self.catalog.bars.iter().map(|b|json!({"id":b.id,"title":b.title,"placement":b.placement,"exclusive":b.exclusive,"visible":self.visible(&b.id)})).collect::<Vec<_>>())
    }
}
/// An installed action returns data only: config checks never write state or launch work.
pub fn configured(rex: &crate::transport::Rex, client: &str) -> Result<Catalog> {
    let value = rex
        .as_client(client, &["do", "agentodon_sidebar_config", "--json"])
        .context("Read sidebar configuration; run agentodon setup to update Rex integration")?;
    let catalog: Catalog =
        serde_json::from_value(value).context("Invalid sidebar configuration returned by Rex")?;
    catalog.validate()?;
    Ok(catalog)
}
/// The pane that should get focus in the active tab before navigation leaves it for
/// `destination` (another tab), if that tab's focus is on a return-focus bar. The
/// layout controller never visits background tabs, so without this the tab would keep
/// the bar focused (and titled after it) until the user came back. Prefers the
/// remembered work pane, then the first work pane in tiled layout order.
pub fn return_target(
    view: &Value,
    catalog: &Catalog,
    destination: &str,
    remembered: Option<&str>,
) -> Option<String> {
    let active = &view["active_window_id"];
    if active == destination {
        return None;
    }
    let window = crate::model::array(&view["windows"])
        .iter()
        .find(|w| &w["window_id"] == active)?;
    let layers = crate::model::array(&window["layers"]);
    let focused = &window["focused_block_id"];
    let on_bar = layers
        .iter()
        .filter(|l| l["kind"] != "floating")
        .flat_map(|l| crate::model::array(&l["blocks"]))
        .find(|b| &b["block_id"] == focused)
        .is_some_and(|b| {
            catalog
                .bars
                .iter()
                .any(|bar| bar.focus == Focus::Return && bar.owns_label(text(&b["label"])))
        });
    if !on_bar {
        return None;
    }
    let work: Vec<&str> = layers
        .iter()
        .flat_map(|l| crate::model::array(&l["blocks"]))
        .filter(|b| !crate::model::internal_label(text(&b["label"])))
        .map(|b| text(&b["block_id"]))
        .collect();
    fn leaf<'a>(node: &'a Value, work: &[&str]) -> Option<&'a str> {
        if let Some(id) = node["block_id"].as_str() {
            return work.contains(&id).then_some(id);
        }
        let split = node.get("split")?;
        leaf(&split["before"], work).or_else(|| leaf(&split["after"], work))
    }
    remembered
        .filter(|id| work.contains(id))
        .or_else(|| {
            layers
                .iter()
                .find(|l| l["kind"] != "floating")
                .and_then(|l| leaf(&l["layout"], &work))
        })
        .or_else(|| work.first().copied())
        .map(str::to_owned)
}
pub fn owned_label(label: &str) -> bool {
    label.starts_with(PREFIX)
        || ["Sidebar", "Sidebar slot", "Agents sidebar", "Agents"].contains(&label)
}
pub fn scoped_visibility(snapshot: &Value, session: &str) -> Value {
    snapshot["session_sidebars"]
        .get(session)
        .cloned()
        .unwrap_or_else(|| {
            // Compatibility with an older, still-running service.
            json!({"agents":snapshot["session_visibility"][session].as_bool().unwrap_or(false)})
        })
}
pub fn command_for(bar: &Definition, session: &str, client: &str, binary: &Path) -> Vec<String> {
    bar.command
        .iter()
        .map(|arg| match arg.as_str() {
            "{session}" => session.into(),
            "{client}" => client.into(),
            "{binary}" => binary.to_string_lossy().into_owned(),
            _ => arg.clone(),
        })
        .collect()
}
pub fn target(command: &Value) -> Option<&str> {
    command
        .get("sidebar")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}
pub fn parse_catalog(value: &Value) -> Result<Catalog> {
    let catalog: Catalog = serde_json::from_value(value.clone())?;
    catalog.validate()?;
    Ok(catalog)
}
pub fn id_from_label(label: &Value) -> Option<&str> {
    text(label).strip_prefix(PREFIX)
}

pub fn layout_config(
    catalog: &Catalog,
    session: &str,
    client: &str,
    binary: &Path,
) -> Result<Value> {
    let directory = state::session_dir(session)?;
    let mut bars = Vec::new();
    for bar in &catalog.bars {
        let state_path = if bar.id == "agents" {
            directory.join("width.json")
        } else {
            let path = directory.join("bars").join(&bar.id);
            state::private_dir(&path)?;
            path.join("width.json")
        };
        let mut definition = json!({"id":bar.id,"placement":bar.placement,"size":bar.size,"focus":bar.focus,"state":state_path,"block":{"flavor":"com.superlogical.terminal.shell","label":bar.label(),"options":{"shell":"none","command":[binary,"run-sidebar","--sidebar",bar.id,"--session",session,"--client",client]}}});
        if bar.id == "agents" {
            definition["labels"] = json!(["Agents", "Agents sidebar", "Sidebar slot", "Sidebar"]);
        }
        if let Some(cwd) = &bar.cwd {
            definition["block"]["options"]["cwd"] = json!(cwd);
        }
        bars.push(definition);
    }
    Ok(
        json!({"bars":bars,"excluded_labels":{"Agentodon picker":true},
        "titles_path": state::window_titles_path(session)?}),
    )
}
