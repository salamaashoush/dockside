//! The libghostty terminal core and the thread that owns it.
//!
//! `Terminal` is neither `Send` nor `Sync`, so one actor thread owns it and
//! everything else talks to that thread through [`Cmd`]. Interactive PTY
//! sessions and one-way log streams run the same actor; a log stream simply
//! has no [`Pty`].

use std::cell::RefCell;
use std::io::Write;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use libghostty_vt::key::{self, Key, Mods, OptionAsAlt};
use libghostty_vt::mode::Mode;
use libghostty_vt::render::{CellIterator, RenderState, RowIterator};
use libghostty_vt::style::Underline;
use libghostty_vt::terminal::{ScrollViewport, Terminal};
use libghostty_vt::{color::Rgb, effect, fmt::Formatter, mouse, paste, point, search};
use portable_pty::{MasterPty, PtySize};
use tokio::sync::oneshot;

use super::content::{
  KeyInput, MouseAction, MouseInput, TerminalCell, TerminalColors, TerminalContent, TerminalLine, TerminalShared,
};
use super::selection::RowSpan;

/// libghostty also caps history by size, at a single page unless told
/// otherwise. High enough that the line limit is the one that applies.
const SCROLLBACK_BYTES: usize = 64 * 1024 * 1024;

/// Ghostty needs a nonzero cell size for image protocols. We draw no images,
/// so any sane constant works.
const CELL_PIXELS: (u32, u32) = (8, 16);

/// Commands applied before a snapshot is published. Bounded so a process that
/// never stops printing still gets drawn.
const MAX_BATCH: usize = 64;

/// How long to look for text before showing what was found so far.
const SEARCH_SLICE: Duration = Duration::from_millis(8);

pub(super) enum Cmd {
  /// Bytes to interpret and display.
  Output(Vec<u8>),
  Key(KeyInput),
  Paste(String),
  Resize {
    cols: u16,
    rows: u16,
  },
  /// Move the viewport by `delta` rows; negative goes into history.
  ScrollDelta(isize),
  ScrollToBottom,
  Mouse(MouseInput),
  Colors(Box<TerminalColors>),
  Find(String),
  FindNext {
    is_above: bool,
  },
  Clear,
  ReadAll(oneshot::Sender<String>),
  Shutdown,
}

type SharedWriter = Rc<RefCell<Box<dyn Write + Send>>>;

/// The child side of an interactive session.
pub(super) struct Pty {
  pub master: Box<dyn MasterPty + Send>,
  pub writer: Box<dyn Write + Send>,
}

/// Answers terminal queries (cursor position, device attributes). Programs
/// such as vim and tmux wait for these replies at startup.
struct Responder(SharedWriter);

impl effect::OnPtyWrite for Responder {
  fn on_pty_write(&mut self, _terminal: &Terminal<'_>, data: &[u8]) {
    if let Err(err) = self.0.borrow_mut().write_all(data) {
      tracing::debug!("terminal reply dropped: {err}");
    }
  }
}

/// A terminal emulator plus everything needed to read its screen.
struct Screen {
  terminal: Terminal<'static>,
  render_state: RenderState<'static>,
  rows: RowIterator<'static>,
  cells: CellIterator<'static>,
  encoder: key::Encoder<'static>,
  mouse: mouse::Encoder<'static>,
  /// While something is looked for.
  search: Option<search::Search<'static>>,
  match_buffer: search::MatchBuffer,
  size: (u16, u16),
}

impl Screen {
  fn new((cols, rows): (u16, u16), scrollback_lines: usize) -> Result<Self> {
    let mut terminal = Terminal::new(cols, rows).context("creating terminal")?;
    terminal
      .set_scrollback_max_lines(scrollback_lines)
      .and_then(|t| t.set_scrollback_max_bytes(SCROLLBACK_BYTES))
      .context("setting scrollback")?;
    terminal
      .resize(cols, rows, CELL_PIXELS.0, CELL_PIXELS.1)
      .context("sizing terminal")?;
    Ok(Self {
      terminal,
      render_state: RenderState::new().context("creating render state")?,
      rows: RowIterator::new().context("creating row iterator")?,
      cells: CellIterator::new().context("creating cell iterator")?,
      encoder: key::Encoder::new().context("creating key encoder")?,
      mouse: mouse::Encoder::new().context("creating mouse encoder")?,
      search: None,
      match_buffer: search::MatchBuffer::new(),
      size: (cols, rows),
    })
  }

  /// Returns whether the size changed.
  fn resize(&mut self, cols: u16, rows: u16) -> Result<bool> {
    if (cols, rows) == self.size {
      return Ok(false);
    }
    self
      .terminal
      .resize(cols, rows, CELL_PIXELS.0, CELL_PIXELS.1)
      .context("resizing terminal")?;
    self.size = (cols, rows);
    Ok(true)
  }

  /// What was looked for, in an otherwise empty screen.
  fn found(&mut self) -> Result<TerminalContent> {
    let Some(search) = &self.search else {
      return Ok(TerminalContent::default());
    };
    let total = search.total_matches().context("counting matches")?;
    let current = search.selected_index().context("reading the match")?;
    let (terminal, size) = (&self.terminal, self.size);
    let in_view = search
      .viewport_matches(terminal, &mut self.match_buffer)
      .context("reading matches")?;
    let matches = in_view.flat_map(|found| Self::spans(terminal, size, &found)).collect();
    let mut current_match = Vec::new();
    if let Some(ix) = current {
      let mut all = search
        .matches(terminal, &mut self.match_buffer)
        .context("reading matches")?;
      current_match = all
        .nth(ix)
        .map(|found| Self::spans(terminal, size, &found))
        .unwrap_or_default();
    }
    Ok(TerminalContent {
      matches,
      current_match,
      found: (current, total),
      ..TerminalContent::default()
    })
  }

  /// Encode a key for the modes the running program has enabled, such as
  /// application cursor keys or the Kitty keyboard protocol.
  fn encode_key(&mut self, input: &KeyInput) -> Result<Vec<u8>> {
    // Control and Alt held together while producing text is `AltGr`: the user
    // typed a character, not a chord.
    if input.ctrl
      && input.alt
      && let Some(text) = &input.text
    {
      return Ok(text.clone().into_bytes());
    }

    let key = key_from_name(&input.key);
    let single_char = if key == Key::Space {
      Some(' ')
    } else {
      let mut chars = input.key.chars();
      chars.next().filter(|_| chars.next().is_none())
    };
    // Alt acts as Meta, so the encoder gets the unmodified character rather
    // than what the layout produced (Option-S must not send `ß`).
    let text = if input.alt {
      single_char.map(String::from)
    } else {
      input.text.clone().or_else(|| single_char.map(String::from))
    }
    .filter(|text| !text.chars().any(char::is_control));

    if key == Key::Unidentified && !input.ctrl && !input.alt {
      return Ok(text.unwrap_or_default().into_bytes());
    }

    let mut mods = Mods::empty();
    mods.set(Mods::CTRL, input.ctrl);
    mods.set(Mods::ALT, input.alt);
    mods.set(Mods::SHIFT, input.shift);

    let mut event = key::Event::new().context("creating key event")?;
    event.set_action(key::Action::Press).set_key(key).set_mods(mods);
    if let Some(c) = single_char {
      event.set_unshifted_codepoint(c);
    }
    if input.shift && single_char.is_some() && text.is_some() {
      event.set_consumed_mods(Mods::SHIFT);
    }
    event.set_utf8(text);

    let mut bytes = Vec::with_capacity(16);
    self
      .encoder
      .set_options_from_terminal(&self.terminal)
      .set_macos_option_as_alt(OptionAsAlt::True)
      .encode_to_vec(&event, &mut bytes)
      .context("encoding key")?;
    Ok(bytes)
  }

  fn encode_paste(&self, text: String) -> Result<Vec<u8>> {
    const BRACKETS: usize = "\x1b[200~\x1b[201~".len();
    let bracketed = self
      .terminal
      .mode(Mode::BRACKETED_PASTE)
      .context("reading paste mode")?;
    let mut data = text.into_bytes();
    let mut out = vec![0; data.len() + BRACKETS];
    let len = paste::encode(&mut data, bracketed, &mut out).context("encoding paste")?;
    out.truncate(len);
    Ok(out)
  }

  /// What to tell a program about the mouse, which may be nothing.
  fn encode_mouse(&mut self, input: MouseInput) -> Result<Vec<u8>> {
    let mut mods = Mods::empty();
    mods.set(Mods::CTRL, input.ctrl);
    mods.set(Mods::ALT, input.alt);
    mods.set(Mods::SHIFT, input.shift);
    let button = match input.button {
      Some(1) => Some(mouse::Button::Left),
      Some(2) => Some(mouse::Button::Middle),
      Some(3) => Some(mouse::Button::Right),
      Some(4) => Some(mouse::Button::Four),
      Some(5) => Some(mouse::Button::Five),
      _ => None,
    };
    let (width, height) = CELL_PIXELS;
    let mut event = mouse::Event::new().context("creating mouse event")?;
    event
      .set_action(match input.action {
        MouseAction::Press => mouse::Action::Press,
        MouseAction::Release => mouse::Action::Release,
        MouseAction::Move => mouse::Action::Motion,
      })
      .set_button(button)
      .set_mods(mods)
      .set_position(mouse::Position {
        x: middle_of(input.col, width),
        y: middle_of(input.row, height),
      });
    let mut bytes = Vec::with_capacity(16);
    self
      .mouse
      .set_options_from_terminal(&self.terminal)
      .set_any_button_pressed(button.is_some() && input.action != MouseAction::Release)
      .set_size(mouse::EncoderSize {
        screen_width: u32::from(self.size.0) * width,
        screen_height: u32::from(self.size.1) * height,
        cell_width: width,
        cell_height: height,
        padding_top: 0,
        padding_bottom: 0,
        padding_right: 0,
        padding_left: 0,
      })
      .and_then(|encoder| encoder.encode_to_vec(&event, &mut bytes))
      .context("encoding mouse")?;
    Ok(bytes)
  }

  fn set_colors(&mut self, colors: &TerminalColors) -> Result<()> {
    let rgb = |(r, g, b): (u8, u8, u8)| Rgb { r, g, b };
    let mut palette = self.terminal.default_color_palette().context("reading colors")?;
    for (slot, color) in palette.0.iter_mut().zip(colors.named) {
      *slot = rgb(color);
    }
    self
      .terminal
      .set_default_color_palette(Some(palette))
      .and_then(|terminal| terminal.set_default_fg_color(Some(rgb(colors.foreground))))
      .and_then(|terminal| terminal.set_default_bg_color(Some(rgb(colors.background))))
      .context("setting colors")?;
    Ok(())
  }

  fn find(&mut self, text: &str) -> Result<()> {
    if text.is_empty() {
      self.search = None;
      return Ok(());
    }
    if self.search.is_none() {
      self.search = Some(search::Search::new(&self.terminal).context("starting a search")?);
    }
    if let Some(search) = &mut self.search {
      search
        .set_needle(&mut self.terminal, text)
        .context("setting what to look for")?;
    }
    Ok(())
  }

  fn find_next(&mut self, is_above: bool) -> Result<()> {
    if let Some(search) = &mut self.search {
      let found = if is_above {
        search.select_next(&self.terminal)
      } else {
        search.select_prev(&self.terminal)
      };
      found.context("going to a match")?;
      // What is in view may have changed with it.
      search.feed(&self.terminal).context("searching")?;
    }
    Ok(())
  }

  /// Look a little further. Returns whether there is more to look at.
  fn search_on(&mut self) -> Result<bool> {
    let Some(search) = &mut self.search else {
      return Ok(false);
    };
    let started = Instant::now();
    search.feed(&self.terminal).context("searching")?;
    loop {
      match search.tick().context("searching")? {
        search::Status::Complete => return Ok(false),
        search::Status::FeedRequired => search.feed(&self.terminal).context("searching")?,
        _ => {}
      }
      if started.elapsed() > SEARCH_SLICE {
        return Ok(true);
      }
    }
  }

  /// The parts of a match that are in the viewport.
  fn spans(
    terminal: &Terminal<'_>,
    (cols, rows): (u16, u16),
    found: &libghostty_vt::selection::Selection<'_>,
  ) -> Vec<RowSpan> {
    let place = |at| terminal.point_from_grid_ref(at, point::Space::Viewport).ok().flatten();
    let (Some(start), Some(end)) = (place(found.start()), place(found.end())) else {
      return Vec::new();
    };
    (start.y..=end.y)
      .filter(|row| *row < u32::from(rows))
      .map(|row| RowSpan {
        row: row as usize,
        start: if row == start.y { usize::from(start.x) } else { 0 },
        end: usize::from(if row == end.y { end.x } else { cols.saturating_sub(1) }),
      })
      .collect()
  }

  fn read_all(&self) -> Result<String> {
    let mut formatter = Formatter::new(&self.terminal).context("reading the text")?;
    let text = formatter.format_alloc(None).context("reading the text")?;
    Ok(String::from_utf8_lossy(&text).trim_end().to_string())
  }

  fn snapshot(&mut self) -> Result<TerminalContent> {
    let scrollbar = self.terminal.scrollbar().context("reading scroll position")?;
    let snapshot = self
      .render_state
      .update(&self.terminal)
      .context("updating render state")?;
    let cursor = snapshot.cursor().context("reading cursor")?;

    let (cols, rows) = (usize::from(self.size.0), usize::from(self.size.1));
    let mut lines = Vec::with_capacity(rows);
    let mut row_iter = self.rows.update(&snapshot).context("reading rows")?;
    while let Some(row) = row_iter.next() {
      let mut cells = Vec::with_capacity(cols);
      let mut cell_iter = self.cells.update(row).context("reading cells")?;
      while let Some(cell) = cell_iter.next() {
        let style = cell.style().context("reading cell style")?;
        let mut fg = cell.fg_color().context("reading cell color")?.map(rgb_tuple);
        let mut bg = cell.bg_color().context("reading cell color")?.map(rgb_tuple);
        if style.inverse {
          std::mem::swap(&mut fg, &mut bg);
        }
        let graphemes = cell.graphemes().context("reading cell text")?;
        cells.push(TerminalCell {
          char: graphemes.first().copied().unwrap_or_default(),
          cluster: (graphemes.len() > 1).then(|| graphemes.iter().collect::<String>().into_boxed_str()),
          fg,
          bg,
          bold: style.bold,
          italic: style.italic,
          underline: !matches!(style.underline, Underline::None),
          strikethrough: style.strikethrough,
          dim: style.faint,
        });
      }
      cells.resize(cols, TerminalCell::default());
      lines.push(TerminalLine { cells });
    }
    snapshot.clean().context("marking frame clean")?;

    Ok(TerminalContent {
      lines,
      cursor_visible: cursor.visible && cursor.viewport.is_some(),
      cursor_row: cursor.viewport.map_or(0, |at| usize::from(at.y)),
      cursor_col: cursor.viewport.map_or(0, |at| usize::from(at.x)),
      top_row: usize::try_from(scrollbar.offset).unwrap_or(usize::MAX),
      total_rows: usize::try_from(scrollbar.total).unwrap_or(usize::MAX),
      title: String::from_utf8_lossy(self.terminal.title().context("reading the title")?).into_owned(),
      takes_mouse: self.terminal.is_mouse_tracking().context("reading mouse mode")?,
      is_full_screen: matches!(
        self.terminal.active_screen().context("reading the screen")?,
        libghostty_vt::screen::Screen::Alternate
      ),
      ..self.found()?
    })
  }
}

/// Own a terminal until the channel closes or [`Cmd::Shutdown`] arrives,
/// publishing one snapshot per batch of commands.
pub(super) fn run(rx: &Receiver<Cmd>, size: (u16, u16), pty: Option<Pty>, shared: &TerminalShared) {
  let scrollback_lines = crate::state::AppSettings::load().terminal_scrollback_lines;
  if let Err(err) = Screen::new(size, scrollback_lines).and_then(|screen| drive(screen, rx, pty, shared)) {
    shared.fail(&err);
  }
  shared.close();
}

fn drive(mut screen: Screen, rx: &Receiver<Cmd>, pty: Option<Pty>, shared: &TerminalShared) -> Result<()> {
  let (master, writer) = match pty {
    Some(pty) => (Some(pty.master), Some(Rc::new(RefCell::new(pty.writer)))),
    None => (None, None),
  };
  if let Some(writer) = &writer {
    screen
      .terminal
      .register_effects(Responder(Rc::clone(writer)))
      .and_then(effect::Effects::with_on_pty_write)
      .context("registering terminal replies")?;
  }
  let send = |bytes: &[u8]| -> Result<()> {
    if let Some(writer) = &writer {
      writer.borrow_mut().write_all(bytes).context("writing to the session")?;
    }
    Ok(())
  };

  shared.publish(screen.snapshot()?);

  let mut open = true;
  let mut is_searching = false;
  while open {
    let first = if is_searching {
      match rx.recv_timeout(Duration::from_millis(1)) {
        Ok(cmd) => Some(cmd),
        Err(RecvTimeoutError::Timeout) => None,
        Err(RecvTimeoutError::Disconnected) => break,
      }
    } else {
      let Ok(cmd) = rx.recv() else { break };
      Some(cmd)
    };
    let mut changed = is_searching;
    for cmd in first.into_iter().chain(rx.try_iter().take(MAX_BATCH)) {
      match cmd {
        Cmd::Output(bytes) => {
          screen.terminal.vt_write(&bytes);
          changed = true;
        }
        Cmd::Key(input) => send(&screen.encode_key(&input)?)?,
        Cmd::Paste(text) => send(&screen.encode_paste(text)?)?,
        Cmd::Resize { cols, rows } => {
          if screen.resize(cols, rows)? {
            // The child only learns its size through the PTY (`SIGWINCH`).
            if let Some(master) = &master {
              master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
              })?;
            }
            changed = true;
          }
        }
        Cmd::ScrollDelta(delta) => {
          screen.terminal.scroll_viewport(ScrollViewport::Delta(delta))?;
          changed = true;
        }
        Cmd::ScrollToBottom => {
          if !screen.terminal.viewport_active()? {
            screen.terminal.scroll_viewport(ScrollViewport::Bottom)?;
            changed = true;
          }
        }
        Cmd::Mouse(input) => send(&screen.encode_mouse(input)?)?,
        Cmd::Colors(colors) => {
          screen.set_colors(&colors)?;
          changed = true;
        }
        Cmd::Find(text) => {
          screen.find(&text)?;
          changed = true;
        }
        Cmd::FindNext { is_above } => {
          screen.find_next(is_above)?;
          changed = true;
        }
        Cmd::Clear => {
          screen.terminal.vt_write(b"\x1b[H\x1b[2J\x1b[3J");
          // The program draws its prompt again.
          send(b"\x0c")?;
          changed = true;
        }
        Cmd::ReadAll(then) => drop(then.send(screen.read_all()?)),
        Cmd::Shutdown => {
          open = false;
          break;
        }
      }
    }
    if changed {
      is_searching = screen.search_on()?;
      shared.publish(screen.snapshot()?);
    }
  }
  Ok(())
}

/// The pixel in the middle of a cell.
fn middle_of(cell: usize, size: u32) -> f32 {
  let cell = f32::from(u16::try_from(cell).unwrap_or(u16::MAX));
  let size = f32::from(u16::try_from(size).unwrap_or(u16::MAX));
  (cell + 0.5) * size
}

fn rgb_tuple(c: Rgb) -> (u8, u8, u8) {
  (c.r, c.g, c.b)
}

fn key_from_name(name: &str) -> Key {
  match name {
    "a" => Key::A,
    "b" => Key::B,
    "c" => Key::C,
    "d" => Key::D,
    "e" => Key::E,
    "f" => Key::F,
    "g" => Key::G,
    "h" => Key::H,
    "i" => Key::I,
    "j" => Key::J,
    "k" => Key::K,
    "l" => Key::L,
    "m" => Key::M,
    "n" => Key::N,
    "o" => Key::O,
    "p" => Key::P,
    "q" => Key::Q,
    "r" => Key::R,
    "s" => Key::S,
    "t" => Key::T,
    "u" => Key::U,
    "v" => Key::V,
    "w" => Key::W,
    "x" => Key::X,
    "y" => Key::Y,
    "z" => Key::Z,
    "0" => Key::Digit0,
    "1" => Key::Digit1,
    "2" => Key::Digit2,
    "3" => Key::Digit3,
    "4" => Key::Digit4,
    "5" => Key::Digit5,
    "6" => Key::Digit6,
    "7" => Key::Digit7,
    "8" => Key::Digit8,
    "9" => Key::Digit9,
    "`" => Key::Backquote,
    "\\" => Key::Backslash,
    "[" => Key::BracketLeft,
    "]" => Key::BracketRight,
    "," => Key::Comma,
    "=" => Key::Equal,
    "-" => Key::Minus,
    "." => Key::Period,
    "'" => Key::Quote,
    ";" => Key::Semicolon,
    "/" => Key::Slash,
    "space" | " " => Key::Space,
    "enter" => Key::Enter,
    "backspace" => Key::Backspace,
    "tab" => Key::Tab,
    "escape" => Key::Escape,
    "up" => Key::ArrowUp,
    "down" => Key::ArrowDown,
    "left" => Key::ArrowLeft,
    "right" => Key::ArrowRight,
    "home" => Key::Home,
    "end" => Key::End,
    "pageup" => Key::PageUp,
    "pagedown" => Key::PageDown,
    "insert" => Key::Insert,
    "delete" => Key::Delete,
    "f1" => Key::F1,
    "f2" => Key::F2,
    "f3" => Key::F3,
    "f4" => Key::F4,
    "f5" => Key::F5,
    "f6" => Key::F6,
    "f7" => Key::F7,
    "f8" => Key::F8,
    "f9" => Key::F9,
    "f10" => Key::F10,
    "f11" => Key::F11,
    "f12" => Key::F12,
    _ => Key::Unidentified,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn screen(cols: u16, rows: u16, output: &str) -> Screen {
    let mut screen = Screen::new((cols, rows), 10_000).unwrap();
    screen.terminal.vt_write(output.as_bytes());
    screen
  }

  fn row_text(content: &TerminalContent, row: usize) -> String {
    let line: String = content.lines[row]
      .cells
      .iter()
      .map(|c| if c.char == '\0' { ' ' } else { c.char })
      .collect();
    line.trim_end().to_string()
  }

  fn numbered_lines(count: usize) -> String {
    use std::fmt::Write;
    (0..count).fold(String::new(), |mut out, n| {
      write!(out, "line {n}\r\n").unwrap();
      out
    })
  }

  fn press(key: &str) -> KeyInput {
    KeyInput {
      key: key.into(),
      ..KeyInput::default()
    }
  }

  #[test]
  fn scrollback_is_reachable_and_measured() {
    let output = numbered_lines(100);
    let mut screen = screen(20, 5, &output);

    let bottom = screen.snapshot().unwrap();
    assert_eq!(bottom.total_rows, 101);
    assert_eq!(bottom.top_row, 96);
    assert_eq!(row_text(&bottom, 0), "line 96");

    screen.terminal.scroll_viewport(ScrollViewport::Delta(-10)).unwrap();
    let scrolled = screen.snapshot().unwrap();
    assert_eq!(scrolled.top_row, 86);
    assert_eq!(row_text(&scrolled, 0), "line 86");
  }

  #[test]
  fn scrollback_holds_thousands_of_lines() {
    let output = numbered_lines(5_000);
    let mut screen = screen(80, 24, &output);
    screen.terminal.scroll_viewport(ScrollViewport::Top).unwrap();
    assert_eq!(row_text(&screen.snapshot().unwrap(), 0), "line 0");
  }

  #[test]
  fn arrows_follow_application_cursor_mode() {
    let mut screen = screen(20, 5, "");
    assert_eq!(screen.encode_key(&press("up")).unwrap(), b"\x1b[A");
    screen.terminal.vt_write(b"\x1b[?1h");
    assert_eq!(screen.encode_key(&press("up")).unwrap(), b"\x1bOA");
  }

  #[test]
  fn text_keys_send_what_the_layout_produced() {
    let mut screen = screen(20, 5, "");
    let shifted = KeyInput {
      text: Some("A".into()),
      shift: true,
      ..press("a")
    };
    assert_eq!(screen.encode_key(&shifted).unwrap(), b"A");
    let accented = KeyInput {
      text: Some("é".into()),
      ..press("é")
    };
    assert_eq!(screen.encode_key(&accented).unwrap(), "é".as_bytes());
    let altgr = KeyInput {
      text: Some("@".into()),
      ctrl: true,
      alt: true,
      ..press("q")
    };
    assert_eq!(screen.encode_key(&altgr).unwrap(), b"@");
  }

  #[test]
  fn control_and_alt_chords() {
    let mut screen = screen(20, 5, "");
    let ctrl_c = KeyInput {
      ctrl: true,
      ..press("c")
    };
    assert_eq!(screen.encode_key(&ctrl_c).unwrap(), b"\x03");
    let alt_b = KeyInput {
      alt: true,
      text: Some("∫".into()),
      ..press("b")
    };
    assert_eq!(screen.encode_key(&alt_b).unwrap(), b"\x1bb");
    assert_eq!(screen.encode_key(&press("enter")).unwrap(), b"\r");
    assert_eq!(screen.encode_key(&press("backspace")).unwrap(), b"\x7f");
    assert_eq!(screen.encode_key(&press("space")).unwrap(), b" ");
  }

  #[test]
  fn paste_is_bracketed_when_the_program_asks() {
    let mut screen = screen(20, 5, "");
    assert_eq!(screen.encode_paste("a\nb".into()).unwrap(), b"a\rb");
    screen.terminal.vt_write(b"\x1b[?2004h");
    assert_eq!(screen.encode_paste("a\nb".into()).unwrap(), b"\x1b[200~a\nb\x1b[201~");
  }

  #[test]
  fn combining_characters_stay_in_their_cell() {
    let mut screen = screen(20, 5, "\x1b[?2027he\u{301}x");
    let content = screen.snapshot().unwrap();
    assert_eq!(content.lines[0].cells[0].cluster.as_deref(), Some("e\u{301}"));
    assert_eq!(content.lines[0].cells[1].char, 'x');
  }

  fn search_all(screen: &mut Screen, text: &str) -> TerminalContent {
    screen.find(text).unwrap();
    while screen.search_on().unwrap() {}
    screen.snapshot().unwrap()
  }

  #[test]
  fn text_is_found_however_far_up_and_in_any_case() {
    let mut screen = screen(20, 5, &format!("Error: error\r\n{}", numbered_lines(3_000)));
    let content = search_all(&mut screen, "ERROR");
    assert_eq!(content.found, (None, 2));
    assert_eq!(content.matches, []);

    screen.find_next(true).unwrap();
    let content = screen.snapshot().unwrap();
    assert_eq!(content.found, (Some(0), 2));
    let row = content.current_match[0].row;
    assert_eq!(row_text(&content, row), "Error: error");
    let starts: Vec<_> = content.matches.iter().map(|span| (span.start, span.end)).collect();
    assert!(starts.contains(&(0, 4)) && starts.contains(&(7, 11)), "{starts:?}");
    assert_eq!(content.current_match[0].start, 7);

    let content = search_all(&mut screen, "");
    assert_eq!((content.found, content.matches.len()), ((None, 0), 0));
  }

  #[test]
  fn programs_hear_of_the_mouse_when_they_ask() {
    let mut screen = screen(20, 5, "");
    let click = MouseInput {
      action: MouseAction::Press,
      button: Some(1),
      col: 4,
      row: 2,
      ctrl: false,
      alt: false,
      shift: false,
    };
    assert_eq!(screen.encode_mouse(click).unwrap(), b"");
    screen.terminal.vt_write(b"\x1b[?1000h\x1b[?1006h");
    assert!(screen.snapshot().unwrap().takes_mouse);
    assert_eq!(screen.encode_mouse(click).unwrap(), b"\x1b[<0;5;3M");
    let wheel = MouseInput {
      button: Some(4),
      ..click
    };
    assert_eq!(screen.encode_mouse(wheel).unwrap(), b"\x1b[<64;5;3M");
  }

  #[test]
  fn numbered_colors_are_the_themes() {
    let mut screen = screen(20, 5, "\x1b[31mred\x1b[0m plain");
    let mut named = [(0, 0, 0); 16];
    named[1] = (1, 2, 3);
    let colors = TerminalColors {
      foreground: (9, 9, 9),
      background: (8, 8, 8),
      named,
    };
    screen.set_colors(&colors).unwrap();
    let cells = &screen.snapshot().unwrap().lines[0].cells;
    assert_eq!(cells[0].fg, Some((1, 2, 3)));
    assert!(cells[5].fg.is_none() || cells[5].fg == Some((9, 9, 9)));
  }

  #[test]
  fn everything_can_be_read_and_programs_name_themselves() {
    let mut screen = screen(20, 3, &format!("\x1b]2;top\x07{}", numbered_lines(50)));
    let text = screen.read_all().unwrap();
    assert!(
      text.starts_with("line 0\nline 1") || text.starts_with("line 0\r\nline 1"),
      "{text:?}"
    );
    assert!(text.ends_with("line 49"));
    let content = screen.snapshot().unwrap();
    assert_eq!(content.title, "top");
    assert!(!content.is_full_screen);
    screen.terminal.vt_write(b"\x1b[?1049h");
    assert!(screen.snapshot().unwrap().is_full_screen);
  }

  #[test]
  fn resize_to_the_same_size_changes_nothing() {
    let mut screen = screen(20, 5, "");
    assert!(!screen.resize(20, 5).unwrap());
    assert!(screen.resize(30, 5).unwrap());
  }
}
