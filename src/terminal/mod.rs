//! Terminal emulation: libghostty for the emulator core, a custom GPUI
//! element for the grid, and one view shared by shells and log streams.

mod content;
mod grid_element;
#[cfg(unix)]
mod log_stream;
#[cfg(unix)]
mod pty_terminal;
mod selection;
mod terminal_view;
#[cfg(not(unix))]
mod unsupported;
#[cfg(unix)]
mod vt;

use std::sync::Arc;

pub use content::{KeyInput, TerminalCell, TerminalContent, TerminalLine, TerminalSessionType, TerminalShared};
#[cfg(unix)]
pub use log_stream::LogStream;
#[cfg(unix)]
pub use pty_terminal::PtyTerminal;
pub use terminal_view::TerminalView;
#[cfg(not(unix))]
pub use unsupported::{LogStream, PtyTerminal};

/// Reports the grid size in `(columns, rows)` once layout has decided it.
pub type ResizeCallback = Arc<dyn Fn(u16, u16) + Send + Sync + 'static>;

/// What [`TerminalView`] needs from a backend: an interactive PTY session or
/// a one-way log stream.
pub trait TerminalSource: Send + Sync + 'static {
  fn shared(&self) -> &Arc<TerminalShared>;
  /// Move the viewport by `delta` rows; negative goes into history.
  fn scroll_by(&self, delta: isize);
  fn scroll_to_bottom(&self);
  fn resize_callback(&self) -> ResizeCallback;
  fn send_key(&self, _input: KeyInput) {}
  fn paste(&self, _text: String) {}
}
