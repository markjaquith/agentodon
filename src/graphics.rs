//! Optional Kitty cards. ANSI and graphics share row geometry and hit targets,
//! but only one renderer paints the card labels. Quiet commands don't consume input.
use crate::{model::Agent, ui::Palette};
use base64::{Engine, engine::general_purpose::STANDARD};
use crossterm::terminal::{self, WindowSize};
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

const IMAGE: u32 = 1;
const DELETE: &str = "\x1b_Ga=d,d=I,i=1,q=2;\x1b\\";
const SYNC_START: &str = "\x1b[?2026h";
const SYNC_END: &str = "\x1b[?2026l";

#[derive(Clone, Copy, PartialEq, Eq)]
struct Grid {
    size: (u16, u16),
    cell: (u32, u32),
}
impl Grid {
    fn from_pty(size: WindowSize) -> Option<Self> {
        let (cols, rows) = (size.columns, size.rows);
        if cols == 0 || rows == 0 || size.width % cols != 0 || size.height % rows != 0 {
            return None;
        }
        let (w, h) = (size.width / cols, size.height / rows);
        ((1..=256).contains(&w) && (1..=256).contains(&h)).then_some(Self {
            size: (cols, rows),
            cell: (w.into(), h.into()),
        })
    }
    fn pixels(self, rows: u16) -> Option<(u32, u32)> {
        let (width, height) = (
            u32::from(self.size.0) * self.cell.0,
            u32::from(rows) * self.cell.1,
        );
        // Bound allocation, and leave unusually small/narrow panes to ANSI text.
        (width >= 80 && (self.cell.1 >= 8) && width.checked_mul(height)? <= 4_000_000)
            .then_some((width, height))
    }
}

pub(crate) struct Graphics {
    grid: Option<Grid>,
    last_frame: Option<(String, u16)>,
    placed: bool,
}
impl Graphics {
    pub(crate) fn new() -> Option<Self> {
        cfg!(target_os = "macos").then(|| {
            let mut result = Self {
                grid: None,
                last_frame: None,
                placed: false,
            };
            result.resize();
            result
        })
    }
    pub(crate) fn resize(&mut self) {
        self.grid = terminal::window_size().ok().and_then(Grid::from_pty);
        // A terminal can discard a placement on resize even at the same grid size.
        self.last_frame = None;
    }
    pub(crate) fn can_render(&self, size: (u16, u16)) -> bool {
        size.1 >= 2
            && self
                .grid
                .is_some_and(|grid| grid.size == size && grid.pixels(size.1 - 1).is_some())
    }
    pub(crate) fn paint(
        &mut self,
        out: &mut impl Write,
        frames: (String, impl FnOnce() -> String, u8, u16),
        size: (u16, u16),
        hits: &BTreeMap<u16, Agent>,
        selected: &str,
        colors: &Palette,
    ) -> io::Result<()> {
        let (frame, without_card_text, phase, scale) = frames;
        if self
            .last_frame
            .as_ref()
            .is_some_and(|(last, last_scale)| *last == frame && *last_scale == scale)
        {
            return Ok(());
        }
        let overlay = self.grid.filter(|g| g.size == size).and_then(|grid| {
            let rows = *hits.last_key_value()?.0;
            let (width, height) = grid.pixels(rows)?;
            let png = native::png(
                width,
                height,
                grid.cell.1,
                hits,
                selected,
                colors,
                (phase, scale),
            )?;
            Some((rows, png))
        });
        out.write_all(SYNC_START.as_bytes())?;
        if self.placed {
            out.write_all(DELETE.as_bytes())?;
            self.placed = false;
        }
        let visible_frame = overlay.as_ref().map(|_| without_card_text());
        let visible_frame = visible_frame.as_deref().unwrap_or(&frame);
        let text = visible_frame
            .strip_prefix(SYNC_START)
            .and_then(|text| text.strip_suffix(SYNC_END))
            .unwrap_or(visible_frame);
        out.write_all(text.as_bytes())?;
        if let Some((rows, png)) = overlay {
            // Mark before writing so cleanup also runs on a partial write.
            self.placed = true;
            transmit(out, size.0, rows, &png)?;
        }
        out.write_all(SYNC_END.as_bytes())?;
        self.last_frame = Some((frame, scale));
        Ok(())
    }
}
impl Drop for Graphics {
    fn drop(&mut self) {
        if self.placed {
            let mut out = io::stdout().lock();
            let _ = out.write_all(format!("{DELETE}{SYNC_END}").as_bytes());
            let _ = out.flush();
        }
    }
}

fn transmit(out: &mut impl Write, columns: u16, rows: u16, png: &[u8]) -> io::Result<()> {
    let encoded = STANDARD.encode(png);
    let mut chunks = encoded.as_bytes().chunks(4096).peekable();
    write!(out, "\x1b[1;1H")?;
    let mut first = true;
    while let Some(chunk) = chunks.next() {
        write!(out, "\x1b_G")?;
        if first {
            write!(
                out,
                "a=T,f=100,t=d,i={IMAGE},p=1,c={columns},r={rows},C=1,z=1,q=2,"
            )?;
            first = false;
        }
        write!(out, "m={};", u8::from(chunks.peek().is_some()))?;
        out.write_all(chunk)?;
        out.write_all(b"\x1b\\")?;
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
mod native {
    use super::*;
    pub(super) fn png(
        _: u32,
        _: u32,
        _: u32,
        _: &BTreeMap<u16, Agent>,
        _: &str,
        _: &Palette,
        _: (u8, u16),
    ) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use crate::model::{State, clean};
    use std::{ffi::c_void, ptr::NonNull};

    #[repr(C)]
    struct Card {
        title: *const u8,
        title_len: usize,
        detail: *const u8,
        detail_len: usize,
        tint: u32,
        row: u32,
        rows: u32,
        selected: u8,
        hollow: u8,
        pulse: u8,
    }
    #[repr(C)]
    struct Theme {
        background: u32,
        selected: u32,
        text: u32,
        subtext: u32,
        muted: u32,
    }
    unsafe extern "C" {
        fn agentodon_card_png(
            width: u32,
            height: u32,
            row_height: u32,
            font_scale: f64,
            cards: *const Card,
            count: usize,
            theme: *const Theme,
        ) -> *mut c_void;
        fn CFDataGetLength(data: *const c_void) -> isize;
        fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
        fn CFRelease(value: *const c_void);
    }
    struct Png(NonNull<c_void>);
    impl Drop for Png {
        fn drop(&mut self) {
            // SAFETY: the renderer returned one owned CFData reference.
            unsafe { CFRelease(self.0.as_ptr()) };
        }
    }

    pub(super) fn png(
        width: u32,
        height: u32,
        row_height: u32,
        hits: &BTreeMap<u16, Agent>,
        selected: &str,
        colors: &Palette,
        (phase, scale): (u8, u16),
    ) -> Option<Vec<u8>> {
        let color = |key: &str| u32::from_str_radix(&colors[key][1..], 16).unwrap_or(0);
        let theme = Theme {
            background: color("background"),
            selected: color("selected"),
            text: color("text"),
            subtext: color("subtext"),
            muted: color("muted"),
        };
        let strings: Vec<_> = hits
            .iter()
            .filter(|(row, _)| *row % 3 == 1)
            .map(|(&row, agent)| (row, agent, clean(&agent.title()), clean(&agent.process)))
            .collect();
        let cards: Vec<_> = strings
            .iter()
            .map(|(row, agent, title, detail)| Card {
                title: title.as_ptr(),
                title_len: title.len(),
                detail: detail.as_ptr(),
                detail_len: detail.len(),
                tint: color(agent.state.name()),
                row: u32::from(*row - 1),
                rows: 1 + u32::from(hits.contains_key(&(*row + 1))),
                selected: u8::from(agent.block_id == selected),
                hollow: u8::from(agent.state.hollow()),
                pulse: if agent.state == State::Working {
                    phase + 1
                } else {
                    0
                },
            })
            .collect();
        // SAFETY: the C ABI structs match graphics.m, and all pointers remain
        // valid for the call. The returned CFData, if any, is owned by Png.
        unsafe {
            let image = Png(NonNull::new(agentodon_card_png(
                width,
                height,
                row_height,
                f64::from(scale) / 100.0,
                cards.as_ptr(),
                cards.len(),
                &theme,
            ))?);
            let len = usize::try_from(CFDataGetLength(image.0.as_ptr())).ok()?;
            let bytes = NonNull::new(CFDataGetBytePtr(image.0.as_ptr()).cast_mut())?;
            (len > 0).then(|| std::slice::from_raw_parts(bytes.as_ptr(), len).to_vec())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn working_card_changes_per_phase_but_idle_card_does_not() {
        let mut hits = BTreeMap::from([(
            1,
            Agent {
                session_id: "s".into(),
                window_id: "w".into(),
                block_id: "b".into(),
                workspace: "Project".into(),
                tab: "Task".into(),
                process: "pi".into(),
                state: crate::model::State::Working,
                pane: String::new(),
            },
        )]);
        let colors = crate::ui::palette();
        let png = |hits: &BTreeMap<u16, Agent>, phase| {
            native::png(300, 40, 40, hits, "b", &colors, (phase, 100)).unwrap()
        };
        let a = png(&hits, 0);
        let b = png(&hits, 1);
        let c = png(&hits, 2);
        assert!(a != b && b != c && a != c);
        hits.get_mut(&1).unwrap().state = crate::model::State::Idle;
        assert_eq!(png(&hits, 0), png(&hits, 1));
        let larger = native::png(300, 40, 40, &hits, "b", &colors, (0, 130)).unwrap();
        assert_ne!(png(&hits, 0), larger);
    }
    #[test]
    fn pixel_only_resize_changes_image_dimensions_not_rows() {
        let grid = |width, height| {
            Grid::from_pty(WindowSize {
                columns: 24,
                rows: 35,
                width,
                height,
            })
        };
        assert_eq!(grid(432, 1925).unwrap().pixels(8), Some((432, 440)));
        assert_eq!(grid(384, 1470).unwrap().pixels(8), Some((384, 336)));
        assert!(grid(0, 0).is_none());
        assert!(grid(433, 1925).is_none());
        assert!(grid(432, 1925).unwrap().pixels(u16::MAX).is_none());
    }

    #[test]
    fn kitty_upload_is_chunked_and_quiet() {
        let data = vec![255; 3073];
        let mut output = Vec::new();
        transmit(&mut output, 24, 8, &data).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(
            output.starts_with("\x1b[1;1H\x1b_Ga=T,f=100,t=d,i=1,p=1,c=24,r=8,C=1,z=1,q=2,m=1;")
        );
        let (first, last) = output.split_once("\x1b\\\x1b_Gm=0;").unwrap();
        assert_eq!(first.rsplit_once(';').unwrap().1.len(), 4096);
        assert_eq!(last.strip_suffix("\x1b\\").unwrap().len(), 4);
    }
}
