//! Mouse-first sidebar content. Rendering is pure; the shared service owns the model.
use crate::{
    control::{self, Subscription},
    graphics::Graphics,
    model::{Agent, State, array, clean, scope_snapshot, text},
    service::DEFAULT_FONT_SCALE,
    sidebars::Renderer,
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
#[derive(Clone, Copy)]
pub struct RenderOptions<'a> {
    pub width: usize,
    pub height: usize,
    pub offset: usize,
    pub help: bool,
    pub font_scale: Option<u16>,
    pub error: &'a str,
    pub bindings: &'a [String],
}
pub fn render(
    snapshot: &Value,
    colors: &Palette,
    options: RenderOptions<'_>,
) -> (String, BTreeMap<u16, Agent>) {
    render_rows(snapshot, colors, options, true, 0)
}

const PULSE_INTERVAL: Duration = Duration::from_millis(220);
const DOT_FRAMES: [&str; 3] = ["•··", "·•·", "··•"];

#[derive(Default)]
struct Pulse {
    phase: u8,
    next: Option<Instant>,
}
impl Pulse {
    fn update(&mut self, now: Instant, running: bool) -> bool {
        let old = self.phase;
        if !running {
            *self = Self::default();
        } else if let Some(next) = self.next {
            if now >= next {
                self.phase = (self.phase + 1) % 3;
                self.next = Some(now + PULSE_INTERVAL);
            }
        } else {
            self.next = Some(now + PULSE_INTERVAL);
        }
        old != self.phase
    }
}

#[derive(Clone, Copy)]
struct FontFooter {
    row: usize,
    keys: &'static str,
    button_width: usize,
}
impl FontFooter {
    fn new(width: usize, height: usize, enabled: bool) -> Option<Self> {
        (enabled && height > 0 && width >= 2).then(|| {
            let (keys, button_width) = if width >= 7 {
                ("[-] [+]", 3)
            } else if width >= 3 {
                ("- +", 1)
            } else {
                ("-+", 1)
            };
            Self {
                row: height - 1,
                keys,
                button_width,
            }
        })
    }
    fn hit(self, column: usize, row: usize) -> Option<Resize> {
        if row != self.row {
            return None;
        }
        if column < self.button_width {
            Some(Resize::Smaller)
        } else if (self.keys.len() - self.button_width..self.keys.len()).contains(&column) {
            Some(Resize::Larger)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resize {
    Smaller,
    Larger,
}

fn card_rows(height: usize, footer: Option<FontFooter>, connected: bool, error: &str) -> usize {
    height.saturating_sub(
        usize::from(footer.is_some()) + usize::from(!connected || !error.is_empty()),
    )
}

fn render_rows(
    snapshot: &Value,
    colors: &Palette,
    options: RenderOptions<'_>,
    paint_cards: bool,
    phase: u8,
) -> (String, BTreeMap<u16, Agent>) {
    let RenderOptions {
        width,
        height,
        offset,
        help,
        font_scale,
        error,
        bindings,
    } = options;
    let entries = agents(snapshot);
    let selected = text(&snapshot["selected"]);
    let footer = FontFooter::new(width, height, font_scale.is_some());
    let status = if !error.is_empty() {
        error
    } else if snapshot["connected"] != true {
        "Rex disconnected · reconnecting"
    } else {
        ""
    };
    let rows = card_rows(height, footer, snapshot["connected"] == true, error);
    let mut lines = Vec::new();
    let mut hits = BTreeMap::new();
    for row in 0..rows {
        let index = row / 3 + offset;
        let part = row % 3;
        let agent = entries.get(index);
        // The bitmap owns both the labels and the selection treatment. Keep
        // the terminal background uniform even at the clipped pane edges.
        let is_selected = paint_cards && agent.is_some_and(|a| a.block_id == selected);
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
            let width = if bar { width - 2 } else { width };
            if !paint_cards {
                lines.push(line);
                continue;
            }
            let (icon, padding) = if width >= 10 {
                (
                    if agent.state == State::Working {
                        DOT_FRAMES[usize::from(phase)]
                    } else {
                        agent.state.icon()
                    },
                    5,
                )
            } else {
                (
                    if agent.state == State::Working {
                        ["•", "●", "·"][usize::from(phase)]
                    } else {
                        agent.state.icon()
                    },
                    3,
                )
            };
            if part == 0 {
                let prefix = padded(&format!(" {icon}"), width.min(padding));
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
                line.push_str(&clip(&format!("{:padding$}{}", "", agent.process), width));
            }
            if bar {
                line.push_str(&format!(
                    "\x1b[{};{}H{}▐",
                    row + 1,
                    width + 2,
                    color(&colors[agent.state.name()], false),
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
        if font_scale.is_some() {
            help_lines.push("+/-: adjust font size");
        }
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
    let status_row = height - usize::from(footer.is_some());
    if status_row > 0 && !status.is_empty() {
        lines.push(format!(
            "\x1b[{status_row};1H{}{}{}",
            color(&colors["background"], true),
            color(&colors["muted"], false),
            padded(status, width)
        ));
    }
    if let Some((footer, scale)) = footer.zip(font_scale) {
        let label = format!(" Text {scale}%");
        let label = if width >= footer.keys.len() + label.len() {
            &label
        } else {
            ""
        };
        lines.push(format!(
            "\x1b[{height};1H{}{}{}{}{}{}",
            color(&colors["background"], true),
            color(&colors["text"], false),
            footer.keys,
            color(&colors["muted"], false),
            label,
            " ".repeat(width - footer.keys.len() - label.len()),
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
    Resize(Resize),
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
        KeyCode::Char('+' | '-') if (key.modifiers - KeyModifiers::SHIFT).is_empty() => {
            Action::Resize(if key.code == KeyCode::Char('+') {
                Resize::Larger
            } else {
                Resize::Smaller
            })
        }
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
    run_sidebar(rex, session, client, "agents", title, Renderer::Text)
}

enum Click {
    Agent(String),
    Resize(Resize),
}
fn click_target(
    hits: &BTreeMap<u16, Agent>,
    footer: Option<FontFooter>,
    column: u16,
    row: u16,
) -> Option<Click> {
    footer
        .and_then(|footer| footer.hit(column.into(), row.into()))
        .map(Click::Resize)
        .or_else(|| {
            hits.get(&row.checked_add(1)?)
                .map(|agent| Click::Agent(agent.block_id.clone()))
        })
}

pub fn run_sidebar(
    rex: &Rex,
    session: &str,
    client: &str,
    sidebar: &str,
    title: &str,
    renderer: Renderer,
) -> Result<()> {
    let signals = Signals::new()?;
    let _terminal = TerminalGuard::enter_titled(title)?;
    let mut graphics = (renderer == Renderer::Graphics)
        .then(Graphics::new)
        .flatten();
    watch_terminal(signals.stopped.clone());
    let (send, receive) = crossbeam_channel::unbounded();
    let _stream = Subscription::start(client, send)?;
    // Resolve this pane once; subsequent tab changes come from the snapshot stream.
    let window = std::env::var("REX_BLOCK").ok().and_then(|block| {
        let described = rex
            .api(
                "session.describe_block",
                Some(session),
                json!({"block_id":block}),
            )
            .ok()?;
        described["block"]["window_id"].as_str().map(str::to_owned)
    });
    let colors = palette();
    let mut snapshot = json!({"connected":false,"agents":[]});
    let (mut offset, mut help, mut error) = (0usize, false, String::new());
    let mut bindings = Vec::new();
    let mut pressed = None;
    let mut old_size = None;
    let mut old_selected = Value::Null;
    let mut dirty = true;
    let mut hits = BTreeMap::new();
    let mut pulse = Pulse::default();
    while !signals.stopped.load(Ordering::Acquire) {
        for event in receive.try_iter() {
            snapshot = scope_snapshot(event, Some(session));
            dirty = true;
        }
        let size = terminal::size()?;
        let resized = old_size != Some(size);
        if resized {
            pressed = None;
            if let Some(graphics) = &mut graphics {
                graphics.resize();
            }
        }
        dirty |= resized;
        old_size = Some(size);
        let entries = agents(&snapshot);
        let scale = snapshot["sidebar_font_scales"][sidebar]
            .as_u64()
            .and_then(|scale| u16::try_from(scale).ok())
            .unwrap_or(DEFAULT_FONT_SCALE);
        let font_scale = graphics
            .as_ref()
            .filter(|graphics| graphics.can_render(size))
            .map(|_| scale);
        let footer = FontFooter::new(size.0.into(), size.1.into(), font_scale.is_some());
        let rows = card_rows(size.1.into(), footer, snapshot["connected"] == true, &error);
        let visible = (rows / 3 + usize::from(rows % 3 == 2)).max(1);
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
        let active = snapshot["active_windows"][session].as_str();
        let foreground = window
            .as_deref()
            .zip(active)
            .is_none_or(|(ours, active)| ours == active);
        let animate = foreground
            && !help
            && size.0 >= 2
            && snapshot["connected"] == true
            && entries
                .iter()
                .skip(offset)
                .take(rows.div_ceil(3))
                .any(|agent| agent.state == State::Working);
        dirty |= pulse.update(Instant::now(), animate);
        if dirty {
            let options = RenderOptions {
                width: size.0.into(),
                height: size.1.into(),
                offset,
                help,
                font_scale,
                error: &error,
                bindings: &bindings,
            };
            let (frame, new_hits) = render_rows(&snapshot, &colors, options, true, pulse.phase);
            hits = new_hits;
            let mut out = io::stdout().lock();
            if let Some(graphics) = &mut graphics {
                graphics.paint(
                    &mut out,
                    (
                        frame,
                        || render_rows(&snapshot, &colors, options, false, 0).0,
                        pulse.phase,
                        scale,
                    ),
                    size,
                    &hits,
                    text(&snapshot["selected"]),
                    &colors,
                )?;
            } else {
                out.write_all(frame.as_bytes())?;
            }
            out.flush()?;
            dirty = false;
        }
        if !event::poll(Duration::from_millis(50))? {
            continue;
        }
        let mut command = None;
        match event::read()? {
            Event::Resize(..) => {
                if let Some(graphics) = &mut graphics {
                    graphics.resize();
                }
            }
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
                Action::Resize(direction) if font_scale.is_some() => {
                    command = Some(font_command(sidebar, direction))
                }
                _ => {}
            },
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollDown => offset = offset.saturating_add(1),
                MouseEventKind::ScrollUp => offset = offset.saturating_sub(1),
                MouseEventKind::Down(MouseButton::Left) => {
                    pressed = click_target(&hits, footer, mouse.column, mouse.row);
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    let target = click_target(&hits, footer, mouse.column, mouse.row);
                    match (pressed.take(), target) {
                        (Some(Click::Resize(start)), Some(Click::Resize(end))) if start == end => {
                            command = Some(font_command(sidebar, end));
                        }
                        (Some(Click::Agent(block)), Some(Click::Agent(_)))
                        | (None, Some(Click::Agent(block)))
                            if entries.iter().any(|a| a.block_id == block) =>
                        {
                            command = Some(json!({"command":"focus","block":block}));
                        }
                        _ => {}
                    }
                }
                _ => {}
            },
            _ => {}
        }
        if let Some(mut command) = command {
            command["session"] = json!(session);
            let result = if command["command"] == "font-scale" {
                // Font controls change shared sidebar content; they do not
                // navigate an app and need no input-device inference.
                control::request(client, command)
            } else {
                rex.input_client(session).and_then(|target| {
                    command["client"] = json!(target);
                    control::request(client, command)
                })
            };
            match result {
                Ok(_) => error.clear(),
                Err(e) => error = clean(&e.to_string()),
            }
        }
        dirty = true;
    }
    Ok(())
}

fn font_command(sidebar: &str, direction: Resize) -> Value {
    json!({
        "command":"font-scale", "sidebar":sidebar,
        "direction":match direction { Resize::Smaller => "smaller", Resize::Larger => "larger" },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spinner_starts_pauses_and_resumes_at_the_first_dot() {
        let now = Instant::now();
        let mut pulse = Pulse::default();
        assert!(!pulse.update(now, true));
        assert!(!pulse.update(now + PULSE_INTERVAL / 2, true));
        assert!(pulse.update(now + PULSE_INTERVAL, true));
        assert_eq!(pulse.phase, 1);
        assert!(pulse.update(now + PULSE_INTERVAL * 2, false));
        assert!(!pulse.update(now + PULSE_INTERVAL * 3, false));
        assert!(!pulse.update(now + PULSE_INTERVAL * 4, true));
        assert_eq!(pulse.phase, 0);
    }

    #[test]
    fn bitmap_has_no_underlying_ansi_selection() {
        let snapshot = json!({"connected":true,"selected":"b","agents":[{
            "session_id":"s","window_id":"w","block_id":"b","workspace":"Project",
            "tab":"Task","process":"pi","state":"done"
        }]});
        let colors = palette();
        let options = RenderOptions {
            width: 24,
            height: 3,
            offset: 0,
            help: false,
            font_scale: Some(100),
            error: "",
            bindings: &[],
        };
        let selected = color(&colors["selected"], true);
        let (text, hits) = render(&snapshot, &colors, options);
        let (underlay, graphics_hits) = render_rows(&snapshot, &colors, options, false, 0);
        assert!(text.contains(&selected));
        assert!(!underlay.contains(&selected));
        assert!(!underlay.contains("Task"));
        assert!(underlay.contains("[-] [+]"));
        assert_eq!(
            hits.keys().collect::<Vec<_>>(),
            graphics_hits.keys().collect::<Vec<_>>()
        );
    }
}
