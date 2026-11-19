use agentodon::ui::{self, Action, RenderOptions, Resize};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use unicode_width::UnicodeWidthStr;

#[test]
fn keys_follow_terminal_conventions() {
    for (code, modifiers, action) in [
        (KeyCode::Char('c'), KeyModifiers::CONTROL, Action::Quit),
        (KeyCode::Char('n'), KeyModifiers::CONTROL, Action::Next),
        (KeyCode::Char('p'), KeyModifiers::CONTROL, Action::Previous),
        (KeyCode::Char('j'), KeyModifiers::ALT, Action::Next),
        (KeyCode::Down, KeyModifiers::NONE, Action::Next),
        (KeyCode::Up, KeyModifiers::NONE, Action::Previous),
        (KeyCode::Char('q'), KeyModifiers::NONE, Action::Ignore),
        (KeyCode::Esc, KeyModifiers::NONE, Action::Escape),
        (KeyCode::Char('?'), KeyModifiers::NONE, Action::Help),
        (
            KeyCode::Char('+'),
            KeyModifiers::SHIFT,
            Action::Resize(Resize::Larger),
        ),
        (
            KeyCode::Char('-'),
            KeyModifiers::NONE,
            Action::Resize(Resize::Smaller),
        ),
    ] {
        assert_eq!(ui::key_action(KeyEvent::new(code, modifiers)), action);
    }
}
#[test]
fn render_has_matching_colors_titles_and_mouse_targets() {
    let snapshot = json!({"connected":true,"selected":"b","agents":[{"session_id":"s","window_id":"w","block_id":"b","workspace":"Project","tab":"Task","process":"pi","state":"done"}]});
    let colors = ui::palette();
    let (frame, hits) = ui::render(
        &snapshot,
        &colors,
        RenderOptions {
            width: 32,
            height: 2,
            offset: 0,
            help: false,
            font_scale: None,
            error: "",
            bindings: &[],
        },
    );
    assert!(frame.contains("Task") && frame.contains("pi"));
    assert!(!frame.contains("Project"));
    assert!(frame.contains(&ui::color(&colors["selected"], true)));
    assert!(frame.contains(" ● "));
    let bar = format!("\x1b[1;32H{}▐", ui::color(&colors["done"], false));
    assert!(frame.contains(&bar) && frame.contains("\x1b[2;32H"));
    assert_eq!(hits[&1].block_id, "b");
    assert_eq!(hits[&2].block_id, "b");
    let (frame, hits) = ui::render(
        &snapshot,
        &colors,
        RenderOptions {
            width: 40,
            height: 12,
            offset: 0,
            help: true,
            font_scale: Some(100),
            error: "",
            bindings: &["cmd+shift+b: toggle sidebar".into()],
        },
    );
    assert!(hits.is_empty());
    assert!(frame.contains("cmd+shift+b"));
    assert!(frame.contains("[-] [+]") && frame.contains("+/-: adjust font size"));
    assert!(!frame.contains("cmd+b"));
    let idle = json!({"connected":true,"selected":"b","agents":[{"session_id":"s","window_id":"w","block_id":"b","workspace":"Project","tab":"Task","process":"pi","state":"idle"}]});
    let (frame, _) = ui::render(
        &idle,
        &colors,
        RenderOptions {
            width: 32,
            height: 2,
            offset: 0,
            help: false,
            font_scale: None,
            error: "",
            bindings: &[],
        },
    );
    let bar = format!("\x1b[1;32H{}▐", ui::color(&colors["idle"], false));
    assert!(frame.contains(" ○ ") && frame.contains(&bar) && frame.contains("\x1b[2;32H"));
}
#[test]
fn unicode_clipping_empty_views_and_zero_dimensions_are_safe() {
    for width in 0..20 {
        assert!(ui::clip("工作 workspace", width).width() <= width);
        let (_, hits) = ui::render(
            &json!({}),
            &ui::palette(),
            RenderOptions {
                width,
                height: 2,
                offset: 0,
                help: false,
                font_scale: Some(100),
                error: "",
                bindings: &[],
            },
        );
        assert!(hits.is_empty());
    }
    assert!(!ui::clip("evil\x1b[31m", 20).contains('\x1b'));
}
#[test]
fn palette_only_accepts_valid_hex_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("theme.toml");
    std::fs::write(
        &path,
        "[theme.custom]\nred = '#123456'\ntext = 'not-an-escape'\n",
    )
    .unwrap();
    let colors = ui::palette_at(&path);
    assert_eq!(colors["blocked"], "#123456");
    assert_eq!(colors["text"], "#cad3f5");
}
