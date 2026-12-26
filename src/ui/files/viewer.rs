//! One file: text to read and change, or a picture.

use std::sync::Arc;

use dockside_core::files::FileContents;
use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::component::{ActiveTheme, Icon, IconName, v_flex};
use gpui_kit::{
  AnyElement, App, Context, Entity, EventEmitter, Image, ImageFormat, KeyDownEvent, Render, SharedString, Subscription,
  Task, Window, div, img, prelude::*,
};

use crate::services::{self, FilePlace, ask_files};
use crate::ui::components::{code_editor, detect_language_from_path, render_loading};
use crate::ui::resource::message;

const TEXT_LIMIT: usize = 2 << 20;
const PICTURE_LIMIT: usize = 30 << 20;

enum Contents {
  Loading,
  Text {
    editor: Entity<EditorState>,
    /// As it is in the file.
    saved: SharedString,
    is_cut: bool,
    _edits: Subscription,
  },
  Picture(Arc<Image>),
  Other,
  Failed(SharedString),
}

/// The file was written, so what is known of it is out of date.
pub struct Saved;

pub struct FileView {
  place: FilePlace,
  pub path: String,
  size: Option<u64>,
  contents: Contents,
  is_dirty: bool,
  wraps: bool,
  work: Task<()>,
}

impl EventEmitter<Saved> for FileView {}

fn picture_format(path: &str) -> Option<ImageFormat> {
  let extension = path.rsplit_once('.')?.1.to_ascii_lowercase();
  Some(match extension.as_str() {
    "png" => ImageFormat::Png,
    "jpg" | "jpeg" => ImageFormat::Jpeg,
    "gif" => ImageFormat::Gif,
    "webp" => ImageFormat::Webp,
    "bmp" => ImageFormat::Bmp,
    "ico" => ImageFormat::Ico,
    "tif" | "tiff" => ImageFormat::Tiff,
    "svg" => ImageFormat::Svg,
    _ => return None,
  })
}

impl FileView {
  pub fn new(place: FilePlace, path: String, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let mut view = Self {
      place,
      path,
      size: None,
      contents: Contents::Loading,
      is_dirty: false,
      wraps: false,
      work: Task::ready(()),
    };
    view.load(window, cx);
    view
  }

  /// Read the file, and drop what was changed here.
  pub fn load(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    let path = self.path.clone();
    let format = picture_format(&path);
    let limit = if format.is_some() { PICTURE_LIMIT } else { TEXT_LIMIT };
    let read = ask_files(
      &self.place,
      cx,
      move |files| async move { files.read(&path, limit).await },
    );
    self.contents = Contents::Loading;
    self.is_dirty = false;
    self.work = cx.spawn_in(window, async move |this, cx| {
      let read = read.await;
      this
        .update_in(cx, |this, window, cx| {
          match read {
            Ok(contents) => this.show(contents, format, window, cx),
            Err(err) => this.contents = Contents::Failed(format!("{err:#}").into()),
          }
          cx.notify();
        })
        .ok();
    });
    cx.notify();
  }

  fn show(
    &mut self,
    contents: FileContents,
    format: Option<ImageFormat>,
    window: &mut Window,
    cx: &mut Context<'_, Self>,
  ) {
    self.size = Some(contents.size);
    if let Some(format) = format.filter(|_| !contents.is_cut) {
      self.contents = Contents::Picture(Arc::new(Image::from_bytes(format, contents.bytes)));
      return;
    }
    let Some(text) = contents.text() else {
      self.contents = Contents::Other;
      return;
    };
    let first_line = text.lines().next().unwrap_or_default();
    let language = detect_language_from_path(&self.path, first_line);
    let editor = cx.new(|cx| {
      code_editor(language, window, cx)
        .line_number(true)
        .searchable(true)
        .soft_wrap(self.wraps)
        .default_value(text)
    });
    let saved = editor.read(cx).value();
    let edits = cx.subscribe(&editor, |this, editor, event, cx| {
      if matches!(event, InputEvent::Change)
        && let Contents::Text { saved, .. } = &this.contents
      {
        this.is_dirty = editor.read(cx).value() != *saved;
        cx.notify();
      }
    });
    self.contents = Contents::Text {
      editor,
      saved,
      is_cut: contents.is_cut,
      _edits: edits,
    };
  }

  /// Follow the file when it, or a folder it is in, got another name.
  pub fn moved(&mut self, from: &str, to: &str) {
    if let Some(rest) = self.path.strip_prefix(from)
      && (rest.is_empty() || rest.starts_with('/'))
    {
      self.path = format!("{to}{rest}");
    }
  }

  pub fn size(&self) -> Option<u64> {
    self.size
  }

  pub fn is_dirty(&self) -> bool {
    self.is_dirty
  }

  pub fn wraps(&self) -> bool {
    self.wraps
  }

  pub fn is_text(&self) -> bool {
    matches!(self.contents, Contents::Text { .. })
  }

  pub fn toggle_wrap(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.wraps = !self.wraps;
    if let Contents::Text { editor, .. } = &self.contents {
      editor.update(cx, |editor, cx| editor.set_soft_wrap(self.wraps, window, cx));
    }
    cx.notify();
  }

  pub fn save(&mut self, cx: &mut Context<'_, Self>) {
    let Contents::Text {
      editor, is_cut: false, ..
    } = &self.contents
    else {
      return;
    };
    if !self.is_dirty {
      return;
    }
    let text = editor.read(cx).value();
    let (path, bytes) = (self.path.clone(), text.as_bytes().to_vec());
    let size = bytes.len() as u64;
    let write = ask_files(
      &self.place,
      cx,
      move |files| async move { files.write(&path, bytes).await },
    );
    self.work = cx.spawn(async move |this, cx| {
      let written = write.await;
      this
        .update(cx, |this, cx| match written {
          Ok(()) => {
            if let Contents::Text { editor, saved, .. } = &mut this.contents {
              // More may have been typed since.
              this.is_dirty = editor.read(cx).value() != text;
              *saved = text;
            }
            this.size = Some(size);
            cx.emit(Saved);
            cx.notify();
          }
          Err(err) => services::report_failure(format!("Couldn't save {}: {err:#}", this.path), cx),
        })
        .ok();
    });
  }

  fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<'_, Self>) {
    let mods = event.keystroke.modifiers;
    if event.keystroke.key == "s" && mods.secondary(cx) && !mods.shift {
      self.save(cx);
      cx.stop_propagation();
    }
  }
}

fn note(text: SharedString, cx: &App) -> impl IntoElement + use<> {
  div()
    .flex_shrink_0()
    .px_4()
    .py_1()
    .text_xs()
    .bg(cx.theme().warning.opacity(0.12))
    .child(text)
}

impl Render for FileView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let body: AnyElement = match &self.contents {
      Contents::Loading => render_loading("file", cx).into_any_element(),
      Contents::Failed(why) => {
        message(IconName::CircleX, "Couldn't show this file", why.clone(), cx).into_any_element()
      }
      Contents::Other => message(
        Icon::new(IconName::File),
        "Not text",
        "Copy it to this computer to open it with something else.",
        cx,
      )
      .into_any_element(),
      Contents::Picture(picture) => div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .child(img(Arc::clone(picture)).max_w_full().max_h_full())
        .into_any_element(),
      Contents::Text { editor, is_cut, .. } => v_flex()
        .size_full()
        .when(*is_cut, |el| {
          el.child(note("Too long to change here. This is its beginning.".into(), cx))
        })
        .child(
          div().flex_1().min_h_0().child(
            Editor::new(editor)
              .size_full()
              .appearance(false)
              .readonly(*is_cut)
              .aria_label("Contents"),
          ),
        )
        .into_any_element(),
    };
    div().size_full().on_key_down(cx.listener(Self::on_key)).child(body)
  }
}
