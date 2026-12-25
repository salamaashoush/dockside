//! A read-only file browser for anything with a file system: containers,
//! volumes and virtual machines.

use std::rc::Rc;

use dockside_core::files::FileEntry;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableState};
use gpui_kit::component::{
  ActiveTheme, Disableable, ElementExt, Icon, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{
  App, ClipboardItem, Context, Div, Entity, IntoElement, KeyDownEvent, Pixels, Render, SharedString, Stateful, Styled,
  Task, WeakEntity, Window, div, prelude::*, px,
};

use super::panes::pane_toolbar;
use super::{Pane, message};
use crate::assets::AppIcon;
use crate::ui::components::{detect_language_from_path, render_loading};

/// Where a [`FilesPane`] gets its files. Paths are absolute.
pub trait FileSource: 'static {
  fn list(&self, path: String, cx: &mut App) -> Task<anyhow::Result<Vec<FileEntry>>>;
  fn read(&self, path: String, cx: &mut App) -> Task<anyhow::Result<String>>;
  /// Where a link leads, and whether that is a directory.
  fn resolve(&self, path: String, cx: &mut App) -> Task<anyhow::Result<(String, bool)>>;
  /// Nobody is looking any more.
  fn close(&self, _cx: &mut App) {}
  fn can_open_in_editor(&self) -> bool {
    false
  }
  fn open_in_editor(&self, _path: &str, _is_dir: bool, _cx: &mut App) {}
}

struct OpenFile {
  path: String,
  editor: Entity<EditorState>,
  /// `None` while reading.
  contents: Option<Result<(), String>>,
}

pub struct FilesPane {
  source: Rc<dyn FileSource>,
  path: String,
  table: Entity<TableState<FileTable>>,
  /// `None` while listing.
  listing: Option<Result<(), String>>,
  open_file: Option<OpenFile>,
  loading: Task<()>,
}

impl FilesPane {
  pub fn open(source: impl FileSource, window: &mut Window, cx: &mut App) -> Pane {
    Pane::new(cx.new(|cx: &mut Context<'_, Self>| {
      cx.on_release(|this, cx| this.source.close(cx)).detach();
      let source: Rc<dyn FileSource> = Rc::new(source);
      let pane = cx.weak_entity();
      let table = cx.new(|cx| {
        let delegate = FileTable {
          entries: Vec::new(),
          sort: (NAME, true),
          available: px(0.),
          source: Rc::clone(&source),
          pane,
        };
        TableState::new(delegate, window, cx)
          .col_movable(false)
          .col_selectable(false)
      });
      let mut pane = Self {
        source,
        path: String::new(),
        table,
        listing: None,
        open_file: None,
        loading: Task::ready(()),
      };
      pane.show_directory("/".to_string(), cx);
      pane
    }))
  }

  fn show_directory(&mut self, path: String, cx: &mut Context<'_, Self>) {
    self.open_file = None;
    self.listing = None;
    self.path.clone_from(&path);
    let entries = self.source.list(path, cx);
    self.loading = cx.spawn(async move |this, cx| {
      let entries = entries.await;
      this
        .update(cx, |this, cx| {
          this.listing = Some(match entries {
            Ok(entries) => {
              this.table.update(cx, |table, cx| {
                table.delegate_mut().set_entries(entries);
                table.clear_selection(cx);
                cx.notify();
              });
              Ok(())
            }
            Err(err) => Err(format!("{err:#}")),
          });
          cx.notify();
        })
        .ok();
    });
    cx.notify();
  }

  fn show_file(&mut self, path: String, window: &mut Window, cx: &mut Context<'_, Self>) {
    let language = detect_language_from_path(&path);
    let editor = cx.new(|cx| {
      EditorState::new(window, cx)
        .language(language)
        .line_number(true)
        .searchable(true)
        .soft_wrap(false)
    });
    self.open_file = Some(OpenFile {
      path: path.clone(),
      editor,
      contents: None,
    });
    let text = self.source.read(path, cx);
    self.loading = cx.spawn_in(window, async move |this, cx| {
      let text = text.await;
      this
        .update_in(cx, |this, window, cx| {
          if let Some(file) = &mut this.open_file {
            file.contents = Some(match text {
              Ok(text) => {
                file.editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
                Ok(())
              }
              Err(err) => Err(format!("{err:#}")),
            });
          }
          cx.notify();
        })
        .ok();
    });
    cx.notify();
  }

  fn follow_link(&mut self, path: String, window: &mut Window, cx: &mut Context<'_, Self>) {
    let target = self.source.resolve(path, cx);
    self.loading = cx.spawn_in(window, async move |this, cx| {
      let target = target.await;
      this
        .update_in(cx, |this, window, cx| match target {
          Ok((path, true)) => this.show_directory(path, cx),
          Ok((path, false)) => this.show_file(path, window, cx),
          Err(err) => {
            this.listing = Some(Err(format!("{err:#}")));
            cx.notify();
          }
        })
        .ok();
    });
  }

  fn open_entry(&mut self, entry: &FileEntry, window: &mut Window, cx: &mut Context<'_, Self>) {
    let path = entry.path.clone();
    if entry.is_symlink {
      self.follow_link(path, window, cx);
    } else if entry.is_dir {
      self.show_directory(path, cx);
    } else {
      self.show_file(path, window, cx);
    }
  }

  fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
    match event.keystroke.key.as_str() {
      "enter" => {
        let table = self.table.read(cx);
        let entry = table
          .selected_row()
          .and_then(|ix| table.delegate().entries.get(ix).cloned());
        if let Some(entry) = entry {
          self.open_entry(&entry, window, cx);
        }
      }
      "backspace" if self.path != "/" => self.show_directory(parent(&self.path), cx),
      _ => {}
    }
  }

  fn render_path(&self, cx: &mut Context<'_, Self>) -> Div {
    let segments = ancestors(&self.path);
    h_flex()
      .flex_1()
      .min_w_0()
      .overflow_hidden()
      .children(segments.into_iter().enumerate().map(|(ix, (label, path))| {
        h_flex()
          .flex_shrink_0()
          .when(ix > 1, |el| {
            el.child(div().text_sm().text_color(cx.theme().muted_foreground).child("/"))
          })
          .child(
            Button::new(("path", ix))
              .label(label)
              .ghost()
              .xsmall()
              .on_click(cx.listener(move |this, _, _, cx| this.show_directory(path.clone(), cx))),
          )
      }))
  }

  fn editor_button(&self, path: String, is_dir: bool) -> Option<Button> {
    self.source.can_open_in_editor().then(|| {
      let source = Rc::clone(&self.source);
      Button::new("open-in-editor")
        .icon(IconName::ExternalLink)
        .ghost()
        .small()
        .tooltip("Open in editor")
        .on_click(move |_, _, cx| source.open_in_editor(&path, is_dir, cx))
    })
  }

  fn render_directory(&self, cx: &mut Context<'_, Self>) -> Div {
    let body = match &self.listing {
      None => render_loading("files", cx).into_any_element(),
      Some(Err(err)) => message(IconName::CircleX, "Couldn't list this folder", err.clone(), cx).into_any_element(),
      Some(Ok(())) if self.table.read(cx).delegate().entries.is_empty() => {
        message(IconName::Folder, "Empty folder", "There are no files here.", cx).into_any_element()
      }
      Some(Ok(())) => {
        let table = self.table.clone();
        div()
          .size_full()
          .on_key_down(cx.listener(Self::on_key))
          .on_prepaint(move |bounds, _, cx| {
            table.update(cx, |table, cx| {
              let available = bounds.size.width;
              if (table.delegate().available - available).abs() > px(1.) {
                table.delegate_mut().available = available;
                table.refresh(cx);
                cx.notify();
              }
            });
          })
          .child(
            DataTable::new(&self.table)
              .bordered(false)
              .stripe(false)
              .accessibility_label("Files"),
          )
          .into_any_element()
      }
    };
    v_flex()
      .size_full()
      .child(
        pane_toolbar(cx)
          .child(
            Button::new("parent")
              .icon(IconName::ArrowUp)
              .ghost()
              .small()
              .tooltip("Enclosing folder")
              .disabled(self.path == "/")
              .on_click(cx.listener(|this, _, _, cx| this.show_directory(parent(&this.path), cx))),
          )
          .child(self.render_path(cx))
          .children(self.editor_button(self.path.clone(), true))
          .child(
            Button::new("reload")
              .icon(Icon::new(AppIcon::Refresh))
              .ghost()
              .small()
              .tooltip("Reload")
              .on_click(cx.listener(|this, _, _, cx| this.show_directory(this.path.clone(), cx))),
          ),
      )
      .child(div().flex_1().min_h_0().child(body))
  }

  fn render_file(&self, file: &OpenFile, cx: &mut Context<'_, Self>) -> Div {
    let body = match &file.contents {
      None => render_loading("file", cx).into_any_element(),
      Some(Err(err)) => message(IconName::CircleX, "Couldn't show this file", err.clone(), cx).into_any_element(),
      Some(Ok(())) => Editor::new(&file.editor)
        .size_full()
        .appearance(false)
        .readonly(true)
        .into_any_element(),
    };
    let path = file.path.clone();
    v_flex()
      .size_full()
      .child(
        pane_toolbar(cx)
          .child(
            Button::new("back")
              .icon(IconName::ArrowLeft)
              .ghost()
              .small()
              .tooltip("Back to the folder")
              .on_click(cx.listener(|this, _, _, cx| this.show_directory(this.path.clone(), cx))),
          )
          .child(div().flex_1().min_w_0().truncate().text_sm().child(path.clone()))
          .child(
            Button::new("copy-path")
              .icon(Icon::new(AppIcon::Copy))
              .ghost()
              .small()
              .tooltip("Copy path")
              .on_click({
                let path = path.clone();
                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
              }),
          )
          .children(self.editor_button(path, false)),
      )
      .child(div().flex_1().min_h_0().child(body))
  }
}

impl Render for FilesPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    match &self.open_file {
      Some(file) => self.render_file(file, cx),
      None => self.render_directory(cx),
    }
  }
}

fn parent(path: &str) -> String {
  match path.trim_end_matches('/').rsplit_once('/') {
    None | Some(("", _)) => "/".to_string(),
    Some((parent, _)) => parent.to_string(),
  }
}

/// Every directory on the way to `path`, from the root, with its label.
fn ancestors(path: &str) -> Vec<(String, String)> {
  let mut found = vec![("/".to_string(), "/".to_string())];
  let mut so_far = String::new();
  for segment in path.split('/').filter(|segment| !segment.is_empty()) {
    so_far = format!("{so_far}/{segment}");
    found.push((segment.to_string(), so_far.clone()));
  }
  found
}

const NAME: &str = "name";
/// Key, title and width. The name takes the space the others leave.
const COLUMNS: [(&str, &str, f32); 4] = [
  (NAME, "Name", 200.),
  ("size", "Size", 90.),
  ("modified", "Modified", 140.),
  ("permissions", "Permissions", 110.),
];

struct FileTable {
  entries: Vec<FileEntry>,
  sort: (&'static str, bool),
  available: Pixels,
  source: Rc<dyn FileSource>,
  pane: WeakEntity<FilesPane>,
}

impl FileTable {
  fn set_entries(&mut self, entries: Vec<FileEntry>) {
    self.entries = entries;
    self.apply_sort();
  }

  fn apply_sort(&mut self) {
    let (key, ascending) = self.sort;
    self.entries.sort_by(|a, b| {
      let order = match key {
        "size" => a.size.cmp(&b.size),
        "modified" => a.modified.cmp(&b.modified),
        "permissions" => a.permissions.cmp(&b.permissions),
        _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
      };
      let order = if ascending { order } else { order.reverse() };
      // Folders stay on top whatever the order.
      b.is_dir.cmp(&a.is_dir).then(order)
    });
  }
}

impl TableDelegate for FileTable {
  fn columns_count(&self, _cx: &App) -> usize {
    COLUMNS.len()
  }

  fn rows_count(&self, _cx: &App) -> usize {
    self.entries.len()
  }

  fn column(&self, col_ix: usize, _cx: &App) -> Column {
    let (key, name, width) = COLUMNS[col_ix];
    let width = if key == NAME {
      let others: f32 = COLUMNS.iter().skip(1).map(|column| column.2).sum();
      px(width).max(self.available - px(others))
    } else {
      px(width)
    };
    let column = Column::new(key, name).width(width).movable(false);
    match self.sort {
      (sorted, true) if sorted == key => column.ascending(),
      (sorted, false) if sorted == key => column.descending(),
      _ => column.sortable(),
    }
  }

  fn render_th(
    &mut self,
    col_ix: usize,
    _window: &mut Window,
    _cx: &mut Context<'_, TableState<Self>>,
  ) -> impl IntoElement {
    div().w_full().when(col_ix == 0, Styled::pl_2).child(COLUMNS[col_ix].1)
  }

  fn perform_sort(
    &mut self,
    col_ix: usize,
    sort: ColumnSort,
    _window: &mut Window,
    cx: &mut Context<'_, TableState<Self>>,
  ) {
    self.sort = match sort {
      ColumnSort::Ascending => (COLUMNS[col_ix].0, true),
      ColumnSort::Descending => (COLUMNS[col_ix].0, false),
      ColumnSort::Default => (NAME, true),
    };
    self.apply_sort();
    cx.notify();
  }

  fn render_tr(
    &mut self,
    row_ix: usize,
    _window: &mut Window,
    _cx: &mut Context<'_, TableState<Self>>,
  ) -> Stateful<Div> {
    let pane = self.pane.clone();
    let entry = self.entries.get(row_ix).cloned();
    div().id(("file", row_ix)).on_click(move |_, window, cx| {
      if let Some(entry) = &entry {
        pane.update(cx, |pane, cx| pane.open_entry(entry, window, cx)).ok();
      }
    })
  }

  fn context_menu(
    &mut self,
    row_ix: usize,
    mut menu: PopupMenu,
    _window: &mut Window,
    _cx: &mut Context<'_, TableState<Self>>,
  ) -> PopupMenu {
    let Some(entry) = self.entries.get(row_ix).cloned() else {
      return menu;
    };
    if self.source.can_open_in_editor() {
      let source = Rc::clone(&self.source);
      let (path, is_dir) = (entry.path.clone(), entry.is_dir);
      menu = menu.item(
        PopupMenuItem::new("Open in editor")
          .icon(IconName::ExternalLink)
          .on_click(move |_, _, cx| source.open_in_editor(&path, is_dir, cx)),
      );
    }
    let copy = |label: &'static str, text: String| {
      PopupMenuItem::new(label)
        .icon(Icon::new(AppIcon::Copy))
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
    };
    menu
      .item(copy("Copy path", entry.path))
      .item(copy("Copy name", entry.name))
  }

  fn render_td(
    &mut self,
    row_ix: usize,
    col_ix: usize,
    _window: &mut Window,
    cx: &mut Context<'_, TableState<Self>>,
  ) -> impl IntoElement {
    let Some(entry) = self.entries.get(row_ix).cloned() else {
      return div().into_any_element();
    };
    let theme = cx.theme();
    let (key, ..) = COLUMNS[col_ix];
    if key != NAME {
      return div()
        .truncate()
        .text_color(theme.muted_foreground)
        .when(key == "permissions", |el| {
          el.font_family(theme.mono_font_family.clone())
        })
        .child(self.cell_label(row_ix, col_ix, cx).unwrap_or_default())
        .into_any_element();
    }
    let icon = if entry.is_symlink {
      IconName::ExternalLink
    } else if entry.is_dir {
      IconName::Folder
    } else {
      IconName::File
    };
    h_flex()
      .pl_2()
      .gap_2()
      .w_full()
      .min_w_0()
      .child(Icon::new(icon).small().text_color(theme.muted_foreground))
      .child(div().truncate().child(entry.name))
      .into_any_element()
  }

  fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<'_, TableState<Self>>) -> impl IntoElement {
    div()
  }

  fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
    let entry = self.entries.get(row_ix)?;
    let label = match COLUMNS[col_ix].0 {
      "size" if entry.is_dir => String::new(),
      "size" => entry.display_size(),
      "modified" => entry.modified.clone(),
      "permissions" => entry.permissions.clone(),
      _ => entry.name.clone(),
    };
    Some(label.into())
  }

  fn row_label(&self, row_ix: usize, _cx: &App) -> Option<SharedString> {
    Some(self.entries.get(row_ix)?.name.clone().into())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn paths_lead_back_to_the_root() {
    assert_eq!(parent("/etc/nginx/conf.d"), "/etc/nginx");
    assert_eq!(parent("/etc"), "/");
    assert_eq!(parent("/"), "/");
    let steps: Vec<_> = ancestors("/etc/nginx").into_iter().map(|(_, path)| path).collect();
    assert_eq!(steps, ["/", "/etc", "/etc/nginx"]);
    assert_eq!(ancestors("/").len(), 1);
  }
}
