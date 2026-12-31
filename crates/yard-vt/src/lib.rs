//! One terminal's emulation backed by `libghostty-vt` 1.1.0 (built from source with Zig).
//!
//! `libghostty-vt` handles are `!Send`: keep each [`Emulator`] on the thread
//! that created it and exchange events or snapshots across threads via channels.

pub use ghostty_vt;

use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use ghostty_vt::style::{Palette as GhosttyPalette, RgbColor};
use ghostty_vt::terminal::{Event, Mode, Options, ProgressState, ScrollViewport};
use ghostty_vt::{Terminal, snapshot};

/// Bytes allowed per scrollback line so the line limit controls eviction while
/// bounding worst-case memory.
const BYTES_PER_LINE: usize = 2048;

/// Default cell size in pixels until the UI supplies measured font metrics.
pub const DEFAULT_CELL: (u16, u16) = (8, 16);

/// How terminal content is exported for readers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFormat {
    Text,
    Html,
    Vt,
}

/// Side-effect events raised while feeding VT output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmuEvent {
    /// Bytes to write back to the PTY in answer to terminal queries.
    Reply(Vec<u8>),
    Title(String),
    /// Shell working directory reported via OSC 7.
    Pwd(String),
    Bell,
    /// Clipboard write request (OSC 52 / 1337 / 5522).
    Clipboard(String),
    /// Desktop notification (OSC 9 / OSC 777).
    Notify { title: String, body: String },
    /// Progress report (OSC 9;4): `None` clears the indicator.
    Progress(Option<u8>),
}

/// Default colors (16 ANSI entries + foreground, background, cursor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    pub ansi: [(u8, u8, u8); 16],
    pub foreground: (u8, u8, u8),
    pub background: (u8, u8, u8),
    pub cursor: (u8, u8, u8),
}

impl Default for Palette {
    fn default() -> Self {
        let h = |v: u32| ((v >> 16) as u8, (v >> 8) as u8, v as u8);
        Palette {
            ansi: [
                h(0x3f454f),
                h(0xff5657),
                h(0x00be19),
                h(0xd68c00),
                h(0x3499ff),
                h(0xb276ff),
                h(0x00c6d3),
                h(0xa7b1bc),
                h(0x6b7380),
                h(0xff7b7c),
                h(0x3ddc4f),
                h(0xf2a92a),
                h(0x62b2ff),
                h(0xc89bff),
                h(0x3cdde8),
                h(0xe1eaf1),
            ],
            foreground: h(0xe1eaf1),
            background: h(0x0f1217),
            cursor: h(0x006fff),
        }
    }
}

fn rgb((r, g, b): (u8, u8, u8)) -> RgbColor {
    RgbColor { r, g, b }
}

/// Expand a 16-color palette into the xterm 256-color table.
pub fn full_palette(p: &Palette) -> [(u8, u8, u8); 256] {
    let mut out = [(0u8, 0u8, 0u8); 256];
    out[..16].copy_from_slice(&p.ansi);
    for i in 16..232 {
        let n = (i - 16) as u8;
        let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
        out[i] = (level(n / 36), level((n / 6) % 6), level(n % 6));
    }
    for i in 232..256 {
        let v = 8 + (i as u8 - 232) * 10;
        out[i] = (v, v, v);
    }
    out
}

/// Return the runtime version string reported by the linked `libghostty-vt`.
pub fn vt_version() -> Result<&'static str, ghostty_vt::Error> {
    ghostty_vt::build_info::version_string()
}

pub struct Emulator {
    term: Terminal,
    events: Vec<EmuEvent>,
    palette: Palette,
    cell: (u16, u16),
}

impl std::fmt::Debug for Emulator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Emulator")
            .field("cols", &self.cols())
            .field("rows", &self.rows())
            .finish()
    }
}

impl Emulator {
    /// Create a terminal of `cols` × `rows` retaining roughly `scrollback` lines.
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        let term = Terminal::new(Options {
            cols: cols.max(1),
            rows: rows.max(1),
            max_scrollback: scrollback.saturating_mul(BYTES_PER_LINE),
        })
        .expect("libghostty-vt terminal");
        let mut emu = Self {
            term,
            events: Vec::new(),
            palette: Palette::default(),
            cell: DEFAULT_CELL,
        };
        let _ = emu
            .term
            .set_scrollback_max_lines(Some(scrollback + scrollback / 8 + 256));
        emu.configure();
        emu
    }

    /// Restore a terminal from a `libghostty-vt` snapshot ([`Self::snapshot`]).
    pub fn from_snapshot(bytes: &[u8], scrollback: usize) -> Result<Self, String> {
        let mut term = snapshot::Decoder::from_slice(bytes)
            .decode()
            .map_err(|e| format!("snapshot: {e:?}"))?;
        let _ = term.set_scrollback_max_bytes(Some(scrollback.saturating_mul(BYTES_PER_LINE)));
        let _ = term.set_scrollback_max_lines(Some(scrollback + scrollback / 8 + 256));
        let mut emu = Self {
            term,
            events: Vec::new(),
            palette: Palette::default(),
            cell: DEFAULT_CELL,
        };
        emu.configure();
        Ok(emu)
    }

    fn configure(&mut self) {
        let _ = self.term.set_title_report(false);
        let _ = self.term.set_terminfo_name(Some("xterm-256color"));
        let _ = self.term.set_xtversion(Some(format!("Yard {}", env!("CARGO_PKG_VERSION"))));
        self.term
            .set_clipboard_write_policy(ghostty_vt::terminal::ClipboardWritePolicy::Allow);
        let _ = self.term.set_size_reports(true);
        let _ = self
            .term
            .resize(self.cols(), self.rows(), self.cell.0.into(), self.cell.1.into());
        let _ = self.term.set_continuation_max_bytes(64 * 1024);
        self.apply_palette();
    }

    fn apply_palette(&mut self) {
        let p = &self.palette;
        let pal = GhosttyPalette(full_palette(p).map(rgb));
        let _ = self.term.set_default_color_palette(Some(pal));
        let _ = self.term.set_default_fg_color(Some(rgb(p.foreground)));
        let _ = self.term.set_default_bg_color(Some(rgb(p.background)));
        let _ = self.term.set_default_cursor_color(Some(rgb(p.cursor)));
    }

    pub fn set_palette(&mut self, palette: Palette) {
        if self.palette != palette {
            self.palette = palette;
            self.apply_palette();
        }
    }

    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// Feed raw PTY output bytes into the emulator and queue resulting events.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.term.vt_write(bytes);
        for ev in self.term.events() {
            let mapped = match ev {
                Event::PtyWrite(b) => EmuEvent::Reply(b),
                Event::Bell => EmuEvent::Bell,
                Event::TitleChanged(t) => EmuEvent::Title(t),
                Event::PwdChanged(p) => EmuEvent::Pwd(p),
                Event::ClipboardWrite(c) => {
                    let text = c
                        .contents
                        .iter()
                        .find(|x| x.mime.starts_with("text"))
                        .or(c.contents.first());
                    EmuEvent::Clipboard(
                        text.map(|x| String::from_utf8_lossy(&x.data).into_owned())
                            .unwrap_or_default(),
                    )
                }
                Event::DesktopNotification { title, body } => EmuEvent::Notify { title, body },
                Event::ProgressReport { state, progress } => EmuEvent::Progress(
                    if matches!(state, ProgressState::Remove) {
                        None
                    } else {
                        Some(progress.unwrap_or(0))
                    },
                ),
                Event::RenderHold(_) => continue,
            };
            self.events.push(mapped);
        }
    }

    pub fn take_events(&mut self) -> Vec<EmuEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.max(1), rows.max(1));
        if self.cols() == cols && self.rows() == rows {
            return;
        }
        let _ = self
            .term
            .resize(cols, rows, self.cell.0.into(), self.cell.1.into());
    }

    pub fn set_cell_size(&mut self, width: u16, height: u16) {
        let cell = (width.max(1), height.max(1));
        if self.cell == cell {
            return;
        }
        self.cell = cell;
        let _ = self
            .term
            .resize(self.cols(), self.rows(), cell.0.into(), cell.1.into());
    }

    pub fn cols(&self) -> u16 {
        self.term.cols().unwrap_or(80)
    }

    pub fn rows(&self) -> u16 {
        self.term.rows().unwrap_or(24)
    }

    pub fn terminal(&self) -> &Terminal {
        &self.term
    }

    pub fn terminal_mut(&mut self) -> &mut Terminal {
        &mut self.term
    }

    pub fn mode(&self, mode: Mode) -> bool {
        self.term.mode(mode).unwrap_or(false)
    }

    pub fn win32_input_mode(&self) -> bool {
        self.mode(Mode::WIN32_INPUT)
    }

    pub fn mouse_shift_capture(&self) -> Option<bool> {
        self.term.mouse_shift_capture().ok().flatten()
    }

    pub fn modify_other_keys_state_2(&self) -> bool {
        self.term.modify_other_keys_state_2().unwrap_or(false)
    }

    pub fn alt_screen(&self) -> bool {
        matches!(
            self.term.active_screen(),
            Ok(ghostty_vt::screen::Screen::Alternate)
        )
    }

    pub fn at_prompt(&self) -> bool {
        self.term.is_cursor_at_prompt().unwrap_or(false)
    }

    pub fn title(&self) -> String {
        self.term.title().map(str::to_owned).unwrap_or_default()
    }

    pub fn history(&self) -> usize {
        self.term.scrollback_rows().unwrap_or(0)
    }

    pub fn display_offset(&self) -> usize {
        match self.term.scrollbar() {
            Ok(s) => (s.total.saturating_sub(s.offset + s.len)) as usize,
            Err(_) => 0,
        }
    }

    pub fn scroll(&mut self, scroll: ScrollViewport) {
        self.term.scroll_viewport(scroll);
    }

    pub fn clear(&mut self, screen: bool) {
        if screen {
            self.feed(b"\x1b[H\x1b[2J");
        }
        self.feed(b"\x1b[3J");
    }

    pub fn text(&self) -> String {
        self.format(TextFormat::Text)
    }

    pub fn format(&self, format: TextFormat) -> String {
        let (format, unwrap, trim) = match format {
            TextFormat::Text => (Format::Plain, true, true),
            TextFormat::Html => (Format::Html, false, false),
            TextFormat::Vt => (Format::Vt, false, false),
        };
        Formatter::new(
            &self.term,
            FormatterOptions::new()
                .with_format(format)
                .with_unwrap(unwrap)
                .with_trim(trim),
        )
        .and_then(|mut f| f.format_alloc())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
    }

    pub fn screen_text(&self) -> Vec<String> {
        let all = self.text();
        let lines: Vec<&str> = all.split('\n').collect();
        let rows = self.rows() as usize;
        let start = lines.len().saturating_sub(rows);
        let mut out: Vec<String> = lines[start..]
            .iter()
            .map(|l| l.trim_end().to_owned())
            .collect();
        out.resize(rows.min(out.len().max(rows)), String::new());
        out
    }

    /// Encode the complete terminal state as a `libghostty-vt` snapshot.
    pub fn snapshot(&self) -> Result<Vec<u8>, String> {
        snapshot::encode(&self.term)
            .map(|b| b.to_vec())
            .map_err(|e| format!("snapshot: {e:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ghostty_vt::Error;
    use ghostty_vt::key::{Action, Encoder, Event as KeyEvent, Key, Mods, Win32KeyEvent};

    #[test]
    fn linked_library_is_1_1_0() {
        assert_eq!(vt_version().unwrap(), "1.1.0");
        assert_eq!(ghostty_vt::build_info::pinned_version(), "1.1.0");
        assert_eq!(ghostty_vt::build_info::major_version().unwrap(), 1);
        assert_eq!(ghostty_vt::build_info::minor_version().unwrap(), 1);
        assert_eq!(ghostty_vt::build_info::patch_version().unwrap(), 0);
    }

    #[test]
    fn feed_resize_and_snapshot_roundtrip() {
        let mut emu = Emulator::new(40, 6, 100);
        emu.feed(b"hello neo-yard\r\nsecond line");
        let lines = emu.screen_text();
        assert_eq!(lines[0], "hello neo-yard");
        assert_eq!(lines[1], "second line");

        let snap = emu.snapshot().expect("snapshot encode");
        let mut restored = Emulator::from_snapshot(&snap, 100).expect("snapshot decode");
        assert_eq!(restored.screen_text()[0], "hello neo-yard");
        restored.resize(20, 4);
        assert_eq!(restored.cols(), 20);
        assert_eq!(restored.rows(), 4);
    }

    #[test]
    fn win32_input_mode_tracking_and_encoding() {
        let mut emu = Emulator::new(80, 24, 100);
        assert!(!emu.win32_input_mode());

        emu.feed(b"\x1b[?9001h");
        assert!(emu.win32_input_mode());

        let mut encoder = Encoder::new().expect("encoder");
        // set_options_from_terminal intentionally resets win32_input to false.
        encoder.set_options_from_terminal(emu.terminal());
        encoder.set_win32_input(true);

        let mut ev = KeyEvent::new().expect("key event");
        ev.set_action(Action::Press)
            .set_key(Key::A)
            .set_mods(Mods::empty())
            .set_utf8(Some("a"));

        let mut buf = Vec::new();
        encoder.encode_to_vec(&ev, &mut buf).expect("encode inferred");
        let inferred = String::from_utf8(buf.clone()).expect("utf8");
        assert!(
            inferred.starts_with("\x1b[") && inferred.ends_with('_'),
            "unexpected win32-input-mode record: {inferred:?}"
        );

        let win32 = Win32KeyEvent {
            virtual_key: 0x41,
            scan_code: 0x1E,
            extended: false,
            has_unicode_char: true,
            unicode_char: b'a' as u16,
        };
        ev.set_win32(win32).expect("set_win32");
        assert_eq!(ev.win32(), win32);

        buf.clear();
        encoder.encode_to_vec(&ev, &mut buf).expect("encode explicit");
        assert_eq!(String::from_utf8(buf).unwrap(), "\x1b[65;30;97;1;0;1_");

        let bad = Win32KeyEvent {
            virtual_key: 0x100,
            ..Default::default()
        };
        assert_eq!(ev.set_win32(bad).unwrap_err(), Error::InvalidValue);

        emu.feed(b"\x1b[?9001l");
        assert!(!emu.win32_input_mode());
    }

    #[test]
    fn mouse_shift_capture_and_modify_other_keys_queries() {
        let mut emu = Emulator::new(80, 24, 100);
        assert_eq!(emu.mouse_shift_capture(), None);
        emu.feed(b"\x1b[>1s");
        assert_eq!(emu.mouse_shift_capture(), Some(true));
        emu.feed(b"\x1b[>0s");
        assert_eq!(emu.mouse_shift_capture(), Some(false));

        assert!(!emu.modify_other_keys_state_2());
        emu.feed(b"\x1b[>4;2m");
        assert!(emu.modify_other_keys_state_2());
        emu.feed(b"\x1b[>4;0m");
        assert!(!emu.modify_other_keys_state_2());
    }

    #[test]
    fn html_formatter_blocks_javascript_osc8_links() {
        let mut emu = Emulator::new(80, 4, 100);
        emu.feed(b"\x1b]8;;javascript:alert(1)\x07bad\x1b]8;;\x07 ");
        emu.feed(b"\x1b]8;;https://example.com\x07ok\x1b]8;;\x07");
        let html = emu.format(TextFormat::Html);
        assert!(!html.contains("javascript:"), "unsafe href leaked: {html}");
        assert!(html.contains("href=\"#\""), "expected neutralized href: {html}");
        assert!(html.contains("https://example.com"), "valid href dropped: {html}");
    }
}
