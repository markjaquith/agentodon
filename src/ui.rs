//! Mouse-first sidebar content. Rendering is pure; the shared service owns the model.
use crate::{
    control::{self, Subscription},
    model::{Agent, array, clean, scope_snapshot, text},
    signals::Signals,
    state,
    transport::Rex,
};
use anyhow::{Result, ensure};
use crossterm::{
    event::{
        self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
    },
    terminal,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{self, IsTerminal, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub type Palette = BTreeMap<String, String>;
pub fn palette_at(path: &Path) -> Palette {
    let mut colors: Palette = [
        ("background", "#24273a"),
        ("selected", "#181926"),
        ("text", "#cad3f5"),
        ("subtext", "#a5adcb"),
        ("muted", "#6e738d"),
        ("idle", "#a6da95"),
        ("blocked", "#ed8796"),
        ("working", "#eed49f"),
        ("done", "#a6da95"),
        ("error", "#ed8796"),
        ("unknown", "#8087a2"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect();
    if let Some(value) = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| toml::from_str::<toml::Value>(&s).ok())
    {
        for (key, source) in [
            ("selected", "crust"),
            ("text", "text"),
            ("subtext", "subtext0"),
            ("muted", "overlay0"),
            ("idle", "green"),
            ("blocked", "red"),
            ("working", "yellow"),
            ("done", "green"),
            ("error", "red"),
            ("unknown", "overlay1"),
        ] {
            if let Some(color) = value
                .get("theme")
                .and_then(|v| v.get("custom"))
                .and_then(|v| v.get(source))
                .and_then(toml::Value::as_str)
            {
                if color.len() == 7
                    && color.starts_with('#')
                    && color[1..].bytes().all(|b| b.is_ascii_hexdigit())
                {
                    colors.insert(key.into(), color.into());
                }
            }
        }
    }
    colors
}
pub fn palette() -> Palette {
    palette_at(&state::home().join(".config/herdr/config.toml"))
}
pub fn color(hex: &str, background: bool) -> String {
    let rgb: Vec<_> = [1, 3, 5]
        .iter()
        .map(|i| u8::from_str_radix(&hex[*i..*i + 2], 16).unwrap_or(0))
        .collect();
    format!(
        "\x1b[{};2;{};{};{}m",
        if background { 48 } else { 38 },
        rgb[0],
        rgb[1],
        rgb[2]
    )
}
pub fn clip(value: &str, width: usize) -> String {
    let value = clean(value);
    if value.width() <= width {
        return value;
    }
    let mut result = String::new();
    let mut used = 0;
    for ch in value.chars() {
        let cells = ch.width().unwrap_or(0);
        if used + cells > width.saturating_sub(1) {
            break;
        }
        result.push(ch);
        used += cells;
    }
    if width > 0 {
        result.push('…');
    }
    result
}
fn padded(value: &str, width: usize) -> String {
    let clipped = clip(value, width);
    format!(
        "{}{}",
        clipped,
        " ".repeat(width.saturating_sub(clipped.width()))
    )
}
pub fn agents(snapshot: &Value) -> Vec<Agent> {
    array(&snapshot["agents"])
        .iter()
        .filter_map(|a| serde_json::from_value(a.clone()).ok())
        .collect()
}
pub struct RenderOptions<'a> {
    pub width: usize,
    pub height: usize,
    pub offset: usize,
    pub help: bool,
    pub error: &'a str,
    pub bindings: &'a [String],
}
pub fn render(
    snapshot: &Value,
    colors: &Palette,
    options: RenderOptions<'_>,
) -> (String, BTreeMap<u16, Agent>) {
    let RenderOptions {
        width,
        height,
        offset,
        help,
        error,
        bindings,
    } = options;
    let entries = agents(snapshot);
    let selected = text(&snapshot["selected"]);
    let footer = if !error.is_empty() {
        error
    } else if snapshot["connected"] != true {
        "Rex disconnected · reconnecting"
    } else {
        ""
    };
    let rows = height.saturating_sub(usize::from(!footer.is_empty()));
    let mut lines = Vec::new();
    let mut hits = BTreeMap::new();
    for row in 0..rows {
        let index = row / 3 + offset;
        let part = row % 3;
        let agent = entries.get(index);
        let is_selected = agent.is_some_and(|a| a.block_id == selected);
        let bg = &colors[if is_selected && part < 2 {
            "selected"
        } else {
            "background"
        }];
        let mut line = format!(
            "\x1b[{};1H{}{}\x1b[{};1H",
            row + 1,
            color(bg, true),
            " ".repeat(width),
            row + 1
        );
        if let Some(agent) = agent {
            if part < 2 {
                hits.insert((row + 1) as u16, agent.clone());
            }
            let bar = is_selected && part < 2 && width >= 8;
            let width = if bar { width - 3 } else { width };
            if part == 0 {
                let prefix = clip(&format!(" {} ", agent.state.icon()), width);
                let name = clip(&agent.title(), width.saturating_sub(prefix.width()));
                line.push_str(&format!(
                    "{}{}\x1b[1m{}{}\x1b[22m",
                    color(&colors[agent.state.name()], false),
                    prefix,
                    color(&colors[if is_selected { "text" } else { "subtext" }], false),
                    name
                ));
            } else if part == 1 {
                line.push_str(&color(&colors["muted"], false));
                line.push_str(&clip(&format!("   {}", agent.process), width));
            }
            if bar {
                line.push_str(&format!(
                    "\x1b[{};{}H{}{}",
                    row + 1,
                    width + 2,
                    color(&colors[agent.state.name()], false),
                    agent.state.bar()[part]
                ));
            }
        } else if row == 0 && entries.is_empty() {
            line.push_str(&color(&colors["muted"], false));
            line.push_str(&clip(
                if snapshot["connected"] == true {
                    " No agents"
                } else {
                    " Connecting to Rex…"
                },
                width,
            ));
        }
        lines.push(line);
    }
    if help {
        let mut help_lines: Vec<&str> = vec!["Agents", "Click: focus agent"];
        help_lines.extend(bindings.iter().map(String::as_str));
        help_lines.extend([
            "Agent actions: Rex palette",
            "j/k or Ctrl-N/P: navigate",
            "Wheel: scroll",
            "Esc: close help",
            "Ctrl-C: close sidebar",
        ]);
        for (row, value) in help_lines.iter().take(rows).enumerate() {
            lines[row] = format!(
                "\x1b[{};1H{}{}{}",
                row + 1,
                color(&colors["selected"], true),
                color(&colors["text"], false),
                padded(value, width)
            );
        }
        hits.clear();
    }
    if height > 0 && !footer.is_empty() {
        lines.push(format!(
            "\x1b[{height};1H{}{}{}",
            color(&colors["background"], true),
            color(&colors["muted"], false),
            padded(footer, width)
        ));
    }
    (
        format!("\x1b[?2026h{}\x1b[0m\x1b[?2026l", lines.join("")),
        hits,
    )
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Quit,
    Help,
    Escape,
    Next,
    Previous,
    Ignore,
}
pub fn key_action(key: KeyEvent) -> Action {
    if key.kind == KeyEventKind::Release {
        return Action::Ignore;
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char('c') if ctrl => Action::Quit,
        KeyCode::Char('n') if ctrl => Action::Next,
        KeyCode::Char('p') if ctrl => Action::Previous,
        KeyCode::Down | KeyCode::Char('j') if !ctrl => Action::Next,
        KeyCode::Up | KeyCode::Char('k') if !ctrl => Action::Previous,
        KeyCode::Char('?') if !ctrl => Action::Help,
        KeyCode::Esc => Action::Escape,
        _ => Action::Ignore,
    }
}
pub struct TerminalGuard;
impl TerminalGuard {
    pub fn enter() -> Result<Self> {
        Self::enter_titled("Agents")
    }
    pub fn enter_titled(title: &str) -> Result<Self> {
        ensure!(
            io::stdin().is_terminal() && io::stdout().is_terminal(),
            "The Agents sidebar needs a terminal; use agentodon start"
        );
        terminal::enable_raw_mode()?;
        let guard = Self;
        let mut out = io::stdout();
        write!(
            out,
            "\x1b]2;{}\x07\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1000h\x1b[?1006h\x1b[2J",
            clean(title)
        )?;
        out.flush()?;
        Ok(guard)
    }
}
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let mut out = io::stdout();
        let _ = write!(
            out,
            "\x1b[?1000l\x1b[?1006l\x1b[?7h\x1b[?25h\x1b[0m\x1b[?1049l"
        );
        let _ = out.flush();
        let _ = terminal::disable_raw_mode();
    }
}
fn help_bindings(rex: &Rex, client: &str, sidebar: &str) -> Vec<String> {
    let Ok(keymap) = rex.as_client(client, &["keymap", "--json"]) else {
        return Vec::new();
    };
    array(&keymap["bindings"])
        .iter()
        .filter_map(|binding| {
            let action = text(&binding["action"]);
            let sidebar_prefix = format!("sidebar_{sidebar}_");
            let label = match action {
                "agents_toggle" => "toggle sidebar",
                "agents_choose" => "choose agent",
                "agents_next" => "next agent",
                "agents_previous" => "previous agent",
                _ => match action.strip_prefix(&sidebar_prefix) {
                    Some("toggle") => "toggle sidebar",
                    Some("show") => "show sidebar",
                    Some("hide") => "hide sidebar",
                    _ => return None,
                },
            };
            Some(clean(&format!(
                "{}: {label}",
                array(&binding["keys"])
                    .iter()
                    .map(text)
                    .collect::<Vec<_>>()
                    .join(" > ")
            )))
        })
        .collect()
}
/// crossterm 0.29 retries a failing terminal read forever. When Rex closes a pane, its
/// session leader exits and macOS revokes the terminal: reads return EOF, poll reports
/// nothing, and the main thread spins without seeing signals. This watchdog ends the
/// process for it, after a grace period for a stop signal the main loop should handle.
fn watch_terminal(stopped: Arc<AtomicBool>) {
    thread::spawn(move || {
        let mut stopping = None;
        loop {
            // SAFETY: isatty only inspects the descriptor; a revoked terminal reports false.
            if unsafe { libc::isatty(0) } == 0 {
                break;
            }
            if stopped.load(Ordering::Acquire) {
                let since = *stopping.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_secs(1) {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(250));
        }
        // SAFETY: the terminal is gone or the main thread is stuck; skip destructors that
        // would write to it and end the process.
        unsafe { libc::_exit(0) }
    });
}
pub fn run(rex: &Rex, session: &str, client: &str) -> Result<()> {
    run_titled(rex, session, client, "Agents")
}
pub fn run_titled(rex: &Rex, session: &str, client: &str, title: &str) -> Result<()> {
    run_sidebar(rex, session, client, "agents", title)
}
pub fn run_sidebar(
    rex: &Rex,
    session: &str,
    client: &str,
    sidebar: &str,
    title: &str,
) -> Result<()> {
    let signals = Signals::new()?;
    let _terminal = TerminalGuard::enter_titled(title)?;
    watch_terminal(signals.stopped.clone());
    let (send, receive) = crossbeam_channel::unbounded();
    let _stream = Subscription::start(client, send)?;
    let colors = palette();
    let mut snapshot = json!({"connected":false,"agents":[]});
    let (mut offset, mut help, mut error) = (0usize, false, String::new());
    let mut bindings = Vec::new();
    let mut pressed: Option<Agent> = None;
    let mut old_size = None;
    let mut old_selected = Value::Null;
    let mut dirty = true;
    let mut hits = BTreeMap::new();
    while !signals.stopped.load(Ordering::Acquire) {
        for event in receive.try_iter() {
            snapshot = scope_snapshot(event, Some(session));
            dirty = true;
        }
        let size = terminal::size()?;
        let resized = old_size != Some(size);
        dirty |= resized;
        old_size = Some(size);
        let entries = agents(&snapshot);
        let visible = usize::from(size.1 / 3).max(1);
        offset = offset.min(entries.len().saturating_sub(visible));
        if snapshot["selected"] != old_selected || resized {
            if let Some(selected) = entries
                .iter()
                .position(|a| snapshot["selected"] == a.block_id)
            {
                if selected < offset || selected >= offset + visible {
                    offset = selected.saturating_sub(visible - 1);
                }
            }
        }
        old_selected = snapshot["selected"].clone();
        if dirty {
            let (frame, new_hits) = render(
                &snapshot,
                &colors,
                RenderOptions {
                    width: size.0.into(),
                    height: size.1.into(),
                    offset,
                    help,
                    error: &error,
                    bindings: &bindings,
                },
            );
            hits = new_hits;
            let mut out = io::stdout().lock();
            out.write_all(frame.as_bytes())?;
            out.flush()?;
            dirty = false;
        }
        if !event::poll(Duration::from_millis(50))? {
            continue;
        }
        let mut command = None;
        match event::read()? {
            Event::Key(key) => match key_action(key) {
                Action::Quit => break,
                Action::Help => {
                    help = !help;
                    if help {
                        bindings = help_bindings(rex, client, sidebar);
                    }
                }
                Action::Escape => help = false,
                Action::Next if !help => command = Some(json!({"command":"next"})),
                Action::Previous if !help => command = Some(json!({"command":"previous"})),
                _ => {}
            },
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollDown => offset = offset.saturating_add(1),
                MouseEventKind::ScrollUp => offset = offset.saturating_sub(1),
                MouseEventKind::Down(MouseButton::Left) => {
                    pressed = hits.get(&(mouse.row + 1)).cloned()
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    if let Some(target) = hits.get(&(mouse.row + 1)) {
                        let target = pressed.take().unwrap_or_else(|| target.clone());
                        if entries.iter().any(|a| a.block_id == target.block_id) {
                            command = Some(json!({"command":"focus","block":target.block_id}));
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
        if let Some(mut command) = command {
            command["session"] = json!(session);
            match control::request(client, command) {
                Ok(_) => error.clear(),
                Err(e) => error = clean(&e.to_string()),
            }
        }
        dirty = true;
    }
    Ok(())
}
