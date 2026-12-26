//! Explores and changes the files of anything with a file system: containers,
//! volumes and virtual machines.

mod tree;
mod viewer;

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;

use dockside_core::files::{FileEntry, join, parent};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{
  ActiveTheme, Disableable, ElementExt, Icon, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{
  AnyElement, App, ClickEvent, ClipboardItem, Context, Div, Entity, ExternalPaths, FocusHandle, Hsla, KeyDownEvent,
  MouseButton, PathPromptOptions, Pixels, Render, ScrollStrategy, SharedString, Stateful, Subscription, Task,
  UniformListScrollHandle, Window, div, prelude::*, px, rems, uniform_list,
};

use self::tree::{Column, Row, Tree, ancestors};
use self::viewer::{FileView, Saved};
use crate::assets::AppIcon;
use crate::keybindings::{DeleteSelected, FocusSearch};
use crate::services::{self, FilePlace, ask_files};
use crate::ui::components::render_loading;
use crate::ui::destructive::{Prompt, confirm};
use crate::ui::prompt::{Field, ask};
use crate::ui::resource::{Pane, message, pane_toolbar};

/// From here on there is room for a file beside the list.
const WIDE: Pixels = px(820.);
/// From these on a list has room for the times and the permissions.
const WITH_TIMES: Pixels = px(440.);
const WITH_MODES: Pixels = px(600.);

type OpenInEditor = Rc<dyn Fn(&str, bool, &mut App)>;
type Change = Box<dyn FnOnce(&mut FilesPane, &mut Window, &mut Context<'_, FilesPane>)>;

pub struct FilesPane {
  place: FilePlace,
  /// Opens a path in the user's editor, if that can reach it.
  editor: Option<OpenInEditor>,
  /// The folder that is shown.
  root: String,
  tree: Tree,
  rows: Rc<Vec<Row>>,
  /// Why the folder can't be shown.
  problem: Option<SharedString>,
  listing: HashMap<String, Task<()>>,

  selected: BTreeSet<String>,
  /// Where a selection of several began, and where it is now.
  anchor: usize,
  cursor: usize,
  /// To select as soon as it is listed.
  awaited: Option<String>,

  file: Option<(Entity<FileView>, [Subscription; 2])>,
  filter: Entity<InputState>,
  width: Pixels,
  /// Of the list, which may share the width with a file.
  list_width: Pixels,
  split: Entity<ResizableState>,
  scroll: UniformListScrollHandle,
  focus: FocusHandle,
  work: Task<()>,
  _filter: Subscription,
}

impl FilesPane {
  pub fn open(place: FilePlace, editor: Option<OpenInEditor>, window: &mut Window, cx: &mut App) -> Pane {
    let pane = cx.new(|cx: &mut Context<'_, Self>| {
      cx.on_release(|this, cx| {
        ask_files(&this.place, cx, |files| async move { files.close().await }).detach();
      })
      .detach();
      let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
      let on_filter = cx.subscribe(&filter, |this: &mut Self, filter, event, cx| {
        if matches!(event, InputEvent::Change) {
          this.tree.filter = filter.read(cx).value().trim().to_lowercase();
          this.arrange(cx);
        }
      });
      let mut pane = Self {
        place,
        editor,
        root: String::new(),
        tree: Tree::new(),
        rows: Rc::default(),
        problem: None,
        listing: HashMap::new(),
        selected: BTreeSet::new(),
        anchor: 0,
        cursor: 0,
        awaited: None,
        file: None,
        filter,
        width: px(0.),
        list_width: px(0.),
        split: cx.new(|_| ResizableState::default()),
        scroll: UniformListScrollHandle::new(),
        focus: cx.focus_handle().tab_stop(true),
        work: Task::ready(()),
        _filter: on_filter,
      };
      pane.go_to("/".into(), cx);
      pane
    });
    let (dirty, started) = (pane.clone(), pane.clone());
    Pane::new(pane)
      .dirty_when(move |cx| dirty.read(cx).is_dirty(cx))
      .on_started(move |cx| started.update(cx, FilesPane::reload))
  }

  fn is_dirty(&self, cx: &App) -> bool {
    self.file.as_ref().is_some_and(|(file, _)| file.read(cx).is_dirty())
  }

  // Showing folders

  fn go_to(&mut self, folder: String, cx: &mut Context<'_, Self>) {
    self.root = folder;
    self.selected.clear();
    (self.anchor, self.cursor) = (0, 0);
    self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    self.reload(cx);
  }

  /// Read what is shown again.
  fn reload(&mut self, cx: &mut Context<'_, Self>) {
    self.problem = None;
    let mut folders = self.tree.unfolded(&self.root);
    folders.push(self.root.clone());
    for folder in folders {
      self.list(folder, cx);
    }
    self.arrange(cx);
  }

  fn list(&mut self, folder: String, cx: &mut Context<'_, Self>) {
    let path = folder.clone();
    let entries = ask_files(&self.place, cx, move |files| async move { files.list(&path).await });
    let listed = folder.clone();
    let listing = cx.spawn(async move |this, cx| {
      let entries = entries.await;
      this
        .update(cx, |this, cx| {
          this.listing.remove(&listed);
          match entries {
            Ok(entries) => this.tree.set_folder(&listed, entries),
            Err(err) if listed == this.root => {
              this.tree.forget(&listed);
              this.problem = Some(format!("{err:#}").into());
            }
            Err(err) => {
              this.tree.forget(&listed);
              tracing::debug!("listing {listed}: {err:#}");
            }
          }
          this.arrange(cx);
        })
        .ok();
    });
    self.listing.insert(folder, listing);
  }

  fn arrange(&mut self, cx: &mut Context<'_, Self>) {
    self.rows = Rc::new(self.tree.rows(&self.root));
    let shown: BTreeSet<&String> = self.rows.iter().map(|row| &row.entry.path).collect();
    self.selected.retain(|path| shown.contains(path));
    let last = self.rows.len().saturating_sub(1);
    self.cursor = self.cursor.min(last);
    self.anchor = self.anchor.min(last);
    let awaited = self.awaited.as_ref();
    let found = awaited.and_then(|path| self.rows.iter().position(|row| row.entry.path == *path));
    if let Some(ix) = found {
      self.awaited = None;
      self.select(ix, false, cx);
    }
    cx.notify();
  }

  fn unfold(&mut self, path: &str, is_open: bool, cx: &mut Context<'_, Self>) {
    self.tree.set_open(path, is_open);
    if is_open && !self.tree.knows(path) {
      self.list(path.to_string(), cx);
    }
    self.arrange(cx);
  }

  // Selecting

  fn select(&mut self, ix: usize, extend: bool, cx: &mut Context<'_, Self>) {
    let Some(row) = self.rows.get(ix) else { return };
    if extend {
      let (from, to) = (self.anchor.min(ix), self.anchor.max(ix));
      let rows = self.rows[from..=to].iter();
      self.selected = rows.map(|row| row.entry.path.clone()).collect();
    } else {
      self.selected = BTreeSet::from([row.entry.path.clone()]);
      self.anchor = ix;
    }
    self.cursor = ix;
    self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
    cx.notify();
  }

  fn toggle(&mut self, ix: usize, cx: &mut Context<'_, Self>) {
    let Some(row) = self.rows.get(ix) else { return };
    let path = row.entry.path.clone();
    if !self.selected.remove(&path) {
      self.selected.insert(path);
    }
    (self.anchor, self.cursor) = (ix, ix);
    cx.notify();
  }

  fn current(&self) -> Option<Rc<FileEntry>> {
    let row = self.rows.get(self.cursor)?;
    let is_selected = self.selected.contains(&row.entry.path);
    is_selected.then(|| Rc::clone(&row.entry))
  }

  /// Where new things go: into the selected folder, or beside the selected
  /// file.
  fn target_folder(&self) -> String {
    match self.current() {
      Some(entry) if entry.is_dir && self.tree.is_open(&entry.path) => entry.path.clone(),
      Some(entry) => parent(&entry.path),
      None => self.root.clone(),
    }
  }

  fn on_click(&mut self, ix: usize, event: &ClickEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.focus.focus(window, cx);
    let mods = event.modifiers();
    if mods.secondary(cx) {
      self.toggle(ix, cx);
    } else if mods.shift {
      self.select(ix, true, cx);
    } else {
      self.select(ix, false, cx);
      let Some(entry) = self.current() else { return };
      let shows_beside = self.width >= WIDE && !entry.is_dir && !entry.is_broken;
      if event.click_count() == 2 || shows_beside {
        self.open_entry(&entry, window, cx);
      }
    }
  }

  fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
    if !self.focus.is_focused(window) {
      return;
    }
    let mods = event.keystroke.modifiers;
    let last = self.rows.len().saturating_sub(1);
    let current = self.current();
    match event.keystroke.key.as_str() {
      "up" if self.selected.is_empty() => self.select(last, false, cx),
      "down" if self.selected.is_empty() => self.select(0, false, cx),
      "up" => self.select(self.cursor.saturating_sub(1), mods.shift, cx),
      "down" => self.select((self.cursor + 1).min(last), mods.shift, cx),
      "home" => self.select(0, mods.shift, cx),
      "end" => self.select(last, mods.shift, cx),
      "right" => match current {
        Some(entry) if entry.is_dir => self.unfold(&entry.path, true, cx),
        _ => {}
      },
      "left" => match current {
        Some(entry) if entry.is_dir && self.tree.is_open(&entry.path) => self.unfold(&entry.path, false, cx),
        Some(entry) => {
          let folder = parent(&entry.path);
          if let Some(ix) = self.rows.iter().position(|row| row.entry.path == folder) {
            self.select(ix, false, cx);
          }
        }
        None => {}
      },
      "enter" => {
        if let Some(entry) = current {
          self.open_entry(&entry, window, cx);
        }
      }
      "f2" => self.ask_rename(window, cx),
      "backspace" if self.root != "/" => self.go_up(cx),
      "a" if mods.secondary(cx) => {
        self.selected = self.rows.iter().map(|row| row.entry.path.clone()).collect();
        cx.notify();
      }
      "escape" if !self.selected.is_empty() => {
        self.selected.clear();
        cx.notify();
      }
      _ => return,
    }
    cx.stop_propagation();
  }

  fn go_up(&mut self, cx: &mut Context<'_, Self>) {
    self.awaited = Some(self.root.clone());
    self.go_to(parent(&self.root), cx);
  }

  // Opening

  fn open_entry(&mut self, entry: &FileEntry, window: &mut Window, cx: &mut Context<'_, Self>) {
    let path = entry.path.clone();
    if entry.is_dir && !entry.is_symlink {
      self.leave_file(Box::new(|this, _, cx| this.go_to(path, cx)), window, cx);
    } else if entry.is_dir {
      let target = ask_files(&self.place, cx, move |files| async move { files.resolve(&path).await });
      self.work = cx.spawn(async move |this, cx| {
        let target = target.await;
        this
          .update(cx, |this, cx| match target {
            Ok(target) => this.go_to(target, cx),
            Err(err) => services::report_failure(format!("{err:#}"), cx),
          })
          .ok();
      });
    } else if self
      .file
      .as_ref()
      .is_none_or(|(file, _)| file.read(cx).path != entry.path)
    {
      self.leave_file(
        Box::new(|this, window, cx| this.show_file(path, window, cx)),
        window,
        cx,
      );
    }
  }

  fn show_file(&mut self, path: String, window: &mut Window, cx: &mut Context<'_, Self>) {
    let place = self.place.clone();
    let file = cx.new(|cx| FileView::new(place, path, window, cx));
    let subscriptions = [
      cx.observe(&file, |_, _, cx| cx.notify()),
      cx.subscribe(&file, |this, _, _: &Saved, cx| this.reload(cx)),
    ];
    self.file = Some((file, subscriptions));
    cx.notify();
  }

  /// Close the file and go on with `then`, but ask first if that loses
  /// changes.
  fn leave_file(&mut self, then: Change, window: &mut Window, cx: &mut Context<'_, Self>) {
    if !self.is_dirty(cx) {
      self.file = None;
      then(self, window, cx);
      cx.notify();
      return;
    }
    let name = self.file.as_ref().map(|(file, _)| file.read(cx).path.clone());
    let prompt = Prompt {
      title: "Discard your changes?".into(),
      consequence: format!("What you changed in {} isn't saved.", name.unwrap_or_default()),
      action: "Discard",
    };
    let (view, then) = (cx.weak_entity(), std::cell::RefCell::new(Some(then)));
    confirm(prompt, window, cx, move |window, cx| {
      let Some(then) = then.borrow_mut().take() else { return };
      view
        .update(cx, |this, cx| {
          this.file = None;
          then(this, window, cx);
          cx.notify();
        })
        .ok();
    });
  }

  // Changing

  /// Do something to files and read their folders again.
  fn change<Fut>(
    &mut self,
    failure: &'static str,
    work: impl FnOnce(dockside_core::files::FileHost) -> Fut + Send + 'static,
    then: impl FnOnce(&mut Self, &mut Window, &mut Context<'_, Self>) + 'static,
    window: &mut Window,
    cx: &mut Context<'_, Self>,
  ) where
    Fut: Future<Output = anyhow::Result<()>> + Send,
  {
    let work = ask_files(&self.place, cx, work);
    self.work = cx.spawn_in(window, async move |this, cx| {
      let result = work.await;
      this
        .update_in(cx, |this, window, cx| {
          match result {
            Ok(()) => then(this, window, cx),
            Err(err) => services::report_failure(format!("{failure}: {err:#}"), cx),
          }
          this.reload(cx);
        })
        .ok();
    });
  }

  fn ask_new(&mut self, is_folder: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
    let folder = self.target_folder();
    let (title, hint) = if is_folder {
      ("New folder", format!("In {folder}"))
    } else {
      ("New file", format!("In {folder}. It opens once it is there."))
    };
    let fields = vec![Field::new("Name", "", window, cx).hint(hint)];
    let view = cx.weak_entity();
    let submit = move |mut values: Vec<String>, window: &mut Window, cx: &mut App| {
      let path = join(&folder, &values.remove(0));
      view
        .update(cx, |this, cx| {
          let made = path.clone();
          if is_folder {
            let work = move |files: dockside_core::files::FileHost| async move { files.make_folder(&path).await };
            this.change("Couldn't make the folder", work, |_, _, _| {}, window, cx);
            this.awaited = Some(made);
            return;
          }
          let work = move |files: dockside_core::files::FileHost| async move {
            anyhow::ensure!(
              files.read(&path, 0).await.is_err(),
              "There already is something with that name"
            );
            files.write(&path, Vec::new()).await
          };
          let open = move |this: &mut Self, window: &mut Window, cx: &mut Context<'_, Self>| {
            this.leave_file(
              Box::new(|this, window, cx| this.show_file(made, window, cx)),
              window,
              cx,
            );
          };
          this.change("Couldn't make the file", work, open, window, cx);
        })
        .ok();
    };
    ask(title, "Create", fields, submit, window, cx);
  }

  fn ask_rename(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    let Some(entry) = self.current() else { return };
    let fields = vec![Field::new("Name", &entry.name, window, cx)];
    let view = cx.weak_entity();
    let title = format!("Rename {}", entry.name);
    let submit = move |mut values: Vec<String>, window: &mut Window, cx: &mut App| {
      let from = entry.path.clone();
      let to = join(&parent(&from), &values.remove(0));
      if from == to {
        return;
      }
      view
        .update(cx, |this, cx| {
          this.awaited = Some(to.clone());
          let (old, new) = (from.clone(), to.clone());
          let work = move |files: dockside_core::files::FileHost| async move { files.rename(&from, &to).await };
          let renamed = move |this: &mut Self, _: &mut Window, cx: &mut Context<'_, Self>| {
            if let Some((file, _)) = &this.file {
              file.update(cx, |file, _| file.moved(&old, &new));
            }
          };
          this.change("Couldn't rename it", work, renamed, window, cx);
        })
        .ok();
    };
    ask(title, "Rename", fields, submit, window, cx);
  }

  fn ask_delete(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    // What is in a selected folder goes with it.
    let selected = &self.selected;
    let is_inside = |path: &str| {
      selected
        .iter()
        .any(|other| path.len() > other.len() && path.starts_with(other) && path.as_bytes()[other.len()] == b'/')
    };
    let paths: Vec<String> = selected.iter().filter(|path| !is_inside(path)).cloned().collect();
    let mut deleted = self.rows.iter().filter(|row| paths.contains(&row.entry.path));
    let has_folder = deleted.any(|row| row.entry.is_dir && !row.entry.is_symlink);
    let title = match paths.as_slice() {
      [] => return,
      [path] => format!("Delete “{}”?", path.rsplit('/').next().unwrap_or(path)),
      paths => format!("Delete {} files and folders?", paths.len()),
    };
    let prompt = Prompt {
      title,
      consequence: if has_folder {
        "Folders go with everything in them. There is no way back.".into()
      } else {
        "There is no way back.".into()
      },
      action: "Delete",
    };
    let view = cx.weak_entity();
    confirm(prompt, window, cx, move |window, cx| {
      let (paths, deleted) = (paths.clone(), paths.clone());
      view
        .update(cx, |this, cx| {
          let work = move |files: dockside_core::files::FileHost| async move { files.remove(&paths).await };
          let close = move |this: &mut Self, _: &mut Window, cx: &mut Context<'_, Self>| {
            let is_gone = |path: &str| {
              deleted
                .iter()
                .any(|gone| path == gone || path.starts_with(&format!("{gone}/")))
            };
            if this.file.as_ref().is_some_and(|(file, _)| is_gone(&file.read(cx).path)) {
              this.file = None;
            }
          };
          this.change("Couldn't delete everything", work, close, window, cx);
        })
        .ok();
    });
  }

  fn upload(&mut self, sources: Vec<PathBuf>, folder: String, window: &mut Window, cx: &mut Context<'_, Self>) {
    let names = sources.iter().filter_map(|source| source.file_name());
    let names = names.map(|name| name.to_string_lossy().into_owned());
    let replaced: Vec<String> = names.filter(|name| self.tree.has(&folder, name)).collect();
    let view = cx.weak_entity();
    let place = self.place.clone();
    let start = move |cx: &mut App| {
      let view = view.clone();
      let then = move |cx: &mut App| {
        view.update(cx, FilesPane::reload).ok();
      };
      services::upload_files(&place, sources.clone(), folder.clone(), then, cx);
    };
    if replaced.is_empty() {
      start(cx);
      return;
    }
    let prompt = Prompt {
      title: match replaced.as_slice() {
        [name] => format!("Replace “{name}”?"),
        names => format!("Replace {} files?", names.len()),
      },
      consequence: "The folder has files with these names. What is in them is lost.".into(),
      action: "Replace",
    };
    confirm(prompt, window, cx, move |_, cx| start(cx));
  }

  fn ask_upload(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    let folder = self.target_folder();
    let chosen = cx.prompt_for_paths(PathPromptOptions {
      files: true,
      directories: true,
      multiple: true,
      prompt: Some("Copy here".into()),
    });
    self.work = cx.spawn_in(window, async move |this, cx| {
      if let Ok(Ok(Some(sources))) = chosen.await {
        this
          .update_in(cx, |this, window, cx| this.upload(sources, folder, window, cx))
          .ok();
      }
    });
  }

  fn ask_download(&self, paths: Vec<String>, cx: &mut Context<'_, Self>) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
      files: false,
      directories: true,
      multiple: false,
      prompt: Some("Copy here".into()),
    });
    let place = self.place.clone();
    cx.spawn(async move |_, cx| {
      if let Ok(Ok(Some(folders))) = chosen.await
        && let Some(folder) = folders.into_iter().next()
      {
        cx.update(|cx| services::download_files(&place, paths, folder, cx));
      }
    })
    .detach();
  }

  // Drawing

  fn menu_item(
    view: &Entity<Self>,
    label: impl Into<SharedString>,
    icon: impl Into<Icon>,
    run: impl Fn(&mut Self, &mut Window, &mut Context<'_, Self>) + 'static,
  ) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label)
      .icon(icon.into())
      .on_click(move |_, window, cx| view.update(cx, |this, cx| run(this, window, cx)))
  }

  /// Everything to do with what is selected, or with the folder.
  fn menu(view: &Entity<Self>, mut menu: PopupMenu, cx: &App) -> PopupMenu {
    let this = view.read(cx);
    let selected: Vec<String> = this.selected.iter().cloned().collect();
    if let Some(entry) = this.current().filter(|_| selected.len() == 1) {
      let opened = Rc::clone(&entry);
      menu = menu.item(Self::menu_item(
        view,
        "Open",
        IconName::FolderOpen,
        move |this, window, cx| {
          this.open_entry(&opened, window, cx);
        },
      ));
      if let Some(editor) = this.editor.clone() {
        let (path, is_dir) = (entry.path.clone(), entry.is_dir);
        menu = menu.item(Self::menu_item(
          view,
          "Open in editor",
          IconName::ExternalLink,
          move |_, _, cx| {
            editor(&path, is_dir, cx);
          },
        ));
      }
      menu = menu.separator();
    }
    if !selected.is_empty() {
      let (copied, count) = (selected.join("\n"), selected.len());
      menu = menu.item(Self::menu_item(
        view,
        "Copy to this computer…",
        IconName::ArrowDown,
        move |this, _, cx| {
          this.ask_download(selected.clone(), cx);
        },
      ));
      if count == 1 {
        menu = menu.item(Self::menu_item(view, "Rename…", AppIcon::Edit, Self::ask_rename));
      }
      menu = menu
        .item(Self::menu_item(view, "Delete…", AppIcon::Trash, Self::ask_delete))
        .item(Self::menu_item(
          view,
          if count == 1 { "Copy path" } else { "Copy paths" },
          AppIcon::Copy,
          move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone())),
        ))
        .separator();
    }
    Self::folder_menu(view, menu, cx)
  }

  fn folder_menu(view: &Entity<Self>, menu: PopupMenu, cx: &App) -> PopupMenu {
    let menu = if matches!(view.read(cx).place, FilePlace::Volume(_)) {
      menu
    } else {
      menu.item(Self::menu_item(
        view,
        "Open shell here",
        AppIcon::Terminal,
        |this, _, cx| {
          let folder = match this.current() {
            Some(entry) if entry.is_dir => entry.path.clone(),
            _ => this.target_folder(),
          };
          services::open_shell_in(&this.place, folder, cx);
        },
      ))
    };
    menu
      .item(Self::menu_item(
        view,
        "New file…",
        IconName::File,
        |this, window, cx| {
          this.ask_new(false, window, cx);
        },
      ))
      .item(Self::menu_item(
        view,
        "New folder…",
        IconName::Folder,
        |this, window, cx| {
          this.ask_new(true, window, cx);
        },
      ))
      .item(Self::menu_item(
        view,
        "Copy files here…",
        IconName::ArrowUp,
        Self::ask_upload,
      ))
  }

  fn render_path(&self, cx: &mut Context<'_, Self>) -> Div {
    let mut segments = ancestors(&self.root);
    // The end of a long path is what tells where this is.
    let is_long = segments.len() > 5;
    if is_long {
      segments.drain(1..segments.len() - 3);
    }
    let muted = cx.theme().muted_foreground;
    h_flex()
      .flex_1()
      .min_w_0()
      .overflow_hidden()
      .children(segments.into_iter().enumerate().map(|(ix, (label, path))| {
        h_flex()
          .flex_shrink_0()
          .text_sm()
          .when(ix == 1 && is_long, |el| el.child(div().text_color(muted).child("…/")))
          .when(ix > 1, |el| el.child(div().text_color(muted).child("/")))
          .child(
            Button::new(("path", ix))
              .label(label)
              .ghost()
              .xsmall()
              .on_click(cx.listener(move |this, _, window, cx| {
                let path = path.clone();
                this.leave_file(Box::new(|this, _, cx| this.go_to(path, cx)), window, cx);
              })),
          )
      }))
  }

  fn render_folder_toolbar(&self, cx: &mut Context<'_, Self>) -> Div {
    let (new, options) = (cx.entity(), cx.entity());
    pane_toolbar(cx)
      .child(
        Button::new("parent")
          .icon(IconName::ArrowUp)
          .ghost()
          .small()
          .tooltip("Enclosing folder")
          .disabled(self.root == "/")
          .on_click(cx.listener(|this, _, _, cx| this.go_up(cx))),
      )
      .child(self.render_path(cx))
      .child(
        div().w(rems(9.)).flex_shrink_0().child(
          Input::new(&self.filter)
            .small()
            .cleanable(true)
            .aria_label("Filter files")
            .prefix(Icon::new(AppIcon::Search).small()),
        ),
      )
      .child(
        Button::new("new")
          .icon(Icon::new(AppIcon::Plus))
          .ghost()
          .small()
          .tooltip("Add")
          .dropdown_menu(move |menu, _, cx| Self::folder_menu(&new, menu, cx)),
      )
      .child(
        Button::new("file-options")
          .icon(IconName::Ellipsis)
          .ghost()
          .small()
          .tooltip("Options")
          .dropdown_menu(move |menu, _, cx| {
            let this = options.read(cx);
            let hidden = Self::menu_item(&options, "Hidden files", IconName::Eye, |this, _, cx| {
              this.tree.shows_hidden = !this.tree.shows_hidden;
              this.arrange(cx);
            });
            let root = this.root.clone();
            let menu = menu
              .item(hidden.checked(this.tree.shows_hidden))
              .item(Self::menu_item(&options, "Reload", AppIcon::Refresh, |this, _, cx| {
                this.reload(cx);
              }))
              .separator()
              .item(Self::menu_item(&options, "Copy path", AppIcon::Copy, |this, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(this.root.clone()));
              }));
            match this.editor.clone() {
              Some(editor) => menu.item(Self::menu_item(
                &options,
                "Open folder in editor",
                IconName::ExternalLink,
                move |_, _, cx| editor(&root, true, cx),
              )),
              None => menu,
            }
          }),
      )
  }

  fn render_columns(&self, cx: &mut Context<'_, Self>) -> Div {
    let theme = cx.theme();
    let (order, is_ascending) = self.tree.order;
    let (has_times, has_modes) = (self.list_width >= WITH_TIMES, self.list_width >= WITH_MODES);
    let (border, muted) = (theme.border, theme.muted_foreground);
    let title = |column: Column, label: &'static str, cx: &mut Context<'_, Self>| {
      let arrow = if is_ascending {
        IconName::ChevronUp
      } else {
        IconName::ChevronDown
      };
      h_flex()
        .id(label)
        .gap_1()
        .cursor_pointer()
        .child(label)
        .when(order == column, |el| el.child(Icon::new(arrow).xsmall()))
        .on_click(cx.listener(move |this, _, _, cx| {
          this.tree.sort_by(column);
          this.arrange(cx);
        }))
    };
    h_flex()
      .flex_shrink_0()
      .h(rems(1.75))
      .px_4()
      .gap_4()
      .border_b_1()
      .border_color(border)
      .text_xs()
      .text_color(muted)
      .child(div().flex_1().min_w_0().child(title(Column::Name, "Name", cx)))
      .child(size_column().justify_end().child(title(Column::Size, "Size", cx)))
      .when(has_times, |el| {
        el.child(time_column().child(title(Column::Modified, "Modified", cx)))
      })
      .when(has_modes, |el| {
        el.child(mode_column().child(title(Column::Permissions, "Permissions", cx)))
      })
  }

  fn render_row(&self, ix: usize, cx: &mut Context<'_, Self>) -> Stateful<Div> {
    let row = &self.rows[ix];
    let entry = &row.entry;
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let is_selected = self.selected.contains(&entry.path);
    let (icon, color) = icon_of(entry, row.is_open, cx);
    let (hover, active) = (theme.list_hover, theme.list_active);
    let chevron = if row.is_open {
      IconName::ChevronDown
    } else {
      IconName::ChevronRight
    };
    let unfolds = entry.is_dir && !entry.is_symlink;
    let (path, is_open) = (entry.path.clone(), row.is_open);
    #[allow(clippy::cast_precision_loss, reason = "nobody nests folders that deep")]
    let indent = rems(row.depth as f32);
    let name = h_flex()
      .flex_1()
      .min_w_0()
      .gap_1p5()
      .pl(indent)
      .child(div().w_4().flex_shrink_0().when(unfolds, |el| {
        el.child(
          div()
            .id(("unfold", ix))
            .cursor_pointer()
            .child(Icon::new(chevron).small().text_color(muted))
            .on_click(cx.listener(move |this, _, _, cx| {
              cx.stop_propagation();
              this.unfold(&path, !is_open, cx);
            })),
        )
      }))
      .child(Icon::new(icon).small().text_color(color))
      .child(
        div()
          .truncate()
          .when(entry.is_broken, |el| el.text_color(muted).line_through())
          .child(entry.name.clone()),
      )
      .when(entry.is_symlink, |el| {
        el.child(Icon::new(IconName::ExternalLink).xsmall().text_color(muted))
      });
    let size = if entry.is_dir {
      String::new()
    } else {
      entry.display_size()
    };
    let modified = match entry.modified {
      Some(at) => dockside_core::time::format_local(at)[..16].to_string(),
      None => entry.modified_text.clone(),
    };
    let (folder, is_folder) = (entry.path.clone(), entry.is_dir);
    let (has_times, has_modes) = (self.list_width >= WITH_TIMES, self.list_width >= WITH_MODES);
    h_flex()
      .id(("file", ix))
      .h(rems(1.75))
      .w_full()
      .px_4()
      .gap_4()
      .text_sm()
      .when(is_selected, |el| el.bg(active))
      .when(!is_selected, |el| el.hover(move |el| el.bg(hover)))
      .child(name)
      .child(size_column().justify_end().text_color(muted).child(size))
      .when(has_times, |el| {
        el.child(time_column().text_color(muted).child(modified))
      })
      .when(has_modes, |el| {
        el.child(
          mode_column()
            .text_xs()
            .font_family(theme.mono_font_family.clone())
            .text_color(muted)
            .child(entry.permissions.clone()),
        )
      })
      .on_mouse_down(
        MouseButton::Right,
        cx.listener(move |this, _, window, cx| {
          // The menu gives the focus back to whatever has it now.
          this.focus.focus(window, cx);
          let is_selected = |row: &Row| this.selected.contains(&row.entry.path);
          if !this.rows.get(ix).is_some_and(is_selected) {
            this.select(ix, false, cx);
          }
        }),
      )
      .on_click(cx.listener(move |this, event, window, cx| this.on_click(ix, event, window, cx)))
      .when(is_folder, |el| {
        el.drag_over::<ExternalPaths>(move |style, _, _, cx| style.bg(cx.theme().drop_target))
          .on_drop(cx.listener(move |this, dropped: &ExternalPaths, window, cx| {
            cx.stop_propagation();
            this.upload(dropped.paths().to_vec(), folder.clone(), window, cx);
          }))
      })
  }

  fn render_list(&self, cx: &mut Context<'_, Self>) -> AnyElement {
    if let Some(problem) = &self.problem {
      return message(IconName::CircleX, "Couldn't show this folder", problem.clone(), cx)
        .child(
          Button::new("retry")
            .label("Try again")
            .outline()
            .small()
            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
        )
        .into_any_element();
    }
    if !self.tree.knows(&self.root) {
      return render_loading("files", cx).into_any_element();
    }
    let body = if self.rows.is_empty() {
      let (title, text) = if self.tree.filter.is_empty() {
        ("Empty folder", "Drop files here to copy them in.")
      } else {
        ("No matches", "Folders that aren't unfolded are not searched.")
      };
      message(IconName::Folder, title, text, cx).into_any_element()
    } else {
      let rows = cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
        range.map(|ix| this.render_row(ix, cx)).collect::<Vec<_>>()
      });
      uniform_list("files", self.rows.len(), rows)
        .track_scroll(&self.scroll)
        .size_full()
        .into_any_element()
    };
    let menu_of = cx.entity();
    let drop_here = cx.theme().drop_target;
    v_flex()
      .size_full()
      .child(self.render_columns(cx))
      .child(
        div()
          .id("file-list")
          .flex_1()
          .min_h_0()
          .child(body)
          .vertical_scrollbar(&self.scroll)
          .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_here))
          .on_drop(cx.listener(|this, dropped: &ExternalPaths, window, cx| {
            this.upload(dropped.paths().to_vec(), this.root.clone(), window, cx);
          }))
          .context_menu(move |menu, _, cx| Self::menu(&menu_of, menu, cx)),
      )
      .into_any_element()
  }

  fn render_status(&self, cx: &App) -> Div {
    let theme = cx.theme();
    let count = self.rows.len();
    let plural = if count == 1 { "" } else { "s" };
    let selected = self.rows.iter().filter(|row| self.selected.contains(&row.entry.path));
    let size: u64 = selected.filter(|row| !row.entry.is_dir).map(|row| row.entry.size).sum();
    let chosen = match self.selected.len() {
      0 => String::new(),
      count if size == 0 => format!("{count} selected"),
      count => format!("{count} selected, {}", dockside_core::docker::format_bytes(size)),
    };
    h_flex()
      .flex_shrink_0()
      .justify_between()
      .px_4()
      .py_1()
      .border_t_1()
      .border_color(theme.border)
      .text_xs()
      .text_color(theme.muted_foreground)
      .child(format!("{count} item{plural}"))
      .child(chosen)
  }

  fn render_folder(&self, cx: &mut Context<'_, Self>) -> Div {
    let view = cx.entity();
    v_flex()
      .size_full()
      .on_prepaint(move |bounds, _, cx| {
        view.update(cx, |this, cx| {
          if (this.list_width - bounds.size.width).abs() > px(1.) {
            this.list_width = bounds.size.width;
            cx.notify();
          }
        });
      })
      .child(self.render_folder_toolbar(cx))
      .child(div().flex_1().min_h_0().child(self.render_list(cx)))
      .child(self.render_status(cx))
  }

  fn render_file(&self, view: &Entity<FileView>, is_beside: bool, cx: &mut Context<'_, Self>) -> Div {
    let file = view.read(cx);
    let (path, is_dirty, is_text, wraps) = (file.path.clone(), file.is_dirty(), file.is_text(), file.wraps());
    let size = file.size().map(dockside_core::docker::format_bytes);
    let name = path.rsplit('/').next().unwrap_or_default().to_string();
    let muted = cx.theme().muted_foreground;
    let close = |this: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<'_, Self>| {
      this.leave_file(Box::new(|_, _, _| {}), window, cx);
    };
    let (options, shown) = (cx.entity(), view.clone());
    let saved = view.clone();
    let editor = self.editor.clone();
    let menu = Button::new("open-file-options")
      .icon(IconName::Ellipsis)
      .ghost()
      .small()
      .tooltip("Options")
      .dropdown_menu(move |menu, _, _| {
        let (reloaded, wrapped) = (shown.clone(), shown.clone());
        let (downloaded, copied, edited) = (path.clone(), path.clone(), path.clone());
        let menu = menu
          .item(Self::menu_item(
            &options,
            "Copy to this computer…",
            IconName::ArrowDown,
            move |this, _, cx| {
              this.ask_download(vec![downloaded.clone()], cx);
            },
          ))
          .item(Self::menu_item(
            &options,
            "Copy path",
            AppIcon::Copy,
            move |_, _, cx| {
              cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
            },
          ));
        let menu = match editor.clone() {
          Some(editor) => menu.item(Self::menu_item(&options, "Open in editor", IconName::ExternalLink, {
            move |_, _, cx| editor(&edited, false, cx)
          })),
          None => menu,
        };
        let menu = menu.separator().item(Self::menu_item(
          &options,
          if is_dirty {
            "Reload, without your changes"
          } else {
            "Reload"
          },
          AppIcon::Refresh,
          move |_, window, cx| reloaded.update(cx, |file, cx| file.load(window, cx)),
        ));
        if is_text {
          let wrap = Self::menu_item(&options, "Wrap lines", AppIcon::Logs, move |_, window, cx| {
            wrapped.update(cx, |file, cx| file.toggle_wrap(window, cx));
          });
          menu.item(wrap.checked(wraps))
        } else {
          menu
        }
      });
    v_flex()
      .size_full()
      .child(
        pane_toolbar(cx)
          .when(!is_beside, |el| {
            el.child(
              Button::new("back")
                .icon(IconName::ArrowLeft)
                .ghost()
                .small()
                .tooltip("Back to the folder")
                .on_click(cx.listener(close)),
            )
          })
          .child(div().min_w_0().truncate().text_sm().child(name))
          .children(size.map(|size| div().flex_shrink_0().text_xs().text_color(muted).child(size)))
          .child(div().flex_1())
          .when(is_dirty, |el| {
            el.child(
              Button::new("save")
                .label("Save")
                .primary()
                .small()
                .on_click(move |_, _, cx| saved.update(cx, FileView::save)),
            )
          })
          .child(menu)
          .when(is_beside, |el| {
            el.child(
              Button::new("close-file")
                .icon(IconName::Close)
                .ghost()
                .small()
                .tooltip("Close the file")
                .on_click(cx.listener(close)),
            )
          }),
      )
      .child(div().flex_1().min_h_0().child(view.clone()))
  }
}

fn size_column() -> Div {
  h_flex().w(rems(5.)).flex_shrink_0()
}

fn time_column() -> Div {
  h_flex().w(rems(8.)).flex_shrink_0()
}

fn mode_column() -> Div {
  h_flex().w(rems(6.)).flex_shrink_0()
}

/// What stands for a file, by what is likely in it.
fn icon_of(entry: &FileEntry, is_open: bool, cx: &App) -> (Icon, Hsla) {
  let theme = cx.theme();
  let muted = theme.muted_foreground;
  if entry.is_dir {
    let icon = if is_open {
      IconName::FolderOpen
    } else {
      IconName::Folder
    };
    return (icon.into(), theme.blue);
  }
  let extension = entry
    .name
    .rsplit_once('.')
    .map(|(_, extension)| extension.to_ascii_lowercase());
  match extension.as_deref() {
    Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" | "tif" | "tiff") => {
      (AppIcon::Image.into(), theme.green)
    }
    Some("log") => (AppIcon::Logs.into(), muted),
    Some("conf" | "cfg" | "ini" | "yaml" | "yml" | "toml" | "json" | "env") => (AppIcon::Config.into(), theme.yellow),
    _ if entry.permissions.contains('x') && !entry.is_symlink => (AppIcon::Terminal.into(), theme.green),
    _ => (IconName::File.into(), muted),
  }
}

impl Render for FilesPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let is_wide = self.width >= WIDE;
    let body = match self.file.as_ref().map(|(file, _)| file.clone()) {
      None => self.render_folder(cx).into_any_element(),
      Some(file) if !is_wide => self.render_file(&file, false, cx).into_any_element(),
      Some(file) => h_resizable("files-split")
        .with_state(&self.split)
        .child(
          resizable_panel()
            .size(px(420.))
            .size_range(px(280.)..px(900.))
            .child(self.render_folder(cx)),
        )
        .child(resizable_panel().child(self.render_file(&file, true, cx)))
        .into_any_element(),
    };
    let view = cx.entity();
    div()
      .size_full()
      .track_focus(&self.focus)
      .on_key_down(cx.listener(Self::on_key))
      // Handled even when nothing is selected, or it would be about whatever
      // the files belong to.
      .on_action(cx.listener(|this, _: &DeleteSelected, window, cx| this.ask_delete(window, cx)))
      .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
        this.filter.update(cx, |filter, cx| filter.focus(window, cx));
      }))
      .on_prepaint(move |bounds, _, cx| {
        view.update(cx, |this, cx| {
          if (this.width - bounds.size.width).abs() > px(1.) {
            this.width = bounds.size.width;
            cx.notify();
          }
        });
      })
      .child(body)
  }
}
