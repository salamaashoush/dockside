//! Detail panes that work for any resource: a shell, and read-only text.

use std::rc::Rc;

use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{
  ActiveTheme, Icon, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{AnyElement, App, Context, Div, Entity, Focusable, Render, SharedString, Task, Window, div, prelude::*};

use super::{Pane, message};
use crate::assets::AppIcon;
use crate::terminal::{TerminalSessionType, TerminalView};
use crate::ui::components::render_loading;

/// The strip of controls above a pane's content.
pub fn pane_toolbar(cx: &App) -> Div {
  h_flex()
    .flex_shrink_0()
    .gap_1()
    .px_4()
    .py_2()
    .border_b_1()
    .border_color(cx.theme().border)
}

/// Chooses between the containers of a pod. Shows nothing when there is no
/// choice to make.
pub(super) fn source_picker(
  sources: &[SharedString],
  selected: usize,
  pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
  if sources.len() < 2 {
    return None;
  }
  let sources = sources.to_vec();
  let pick = Rc::new(pick);
  Some(
    Button::new("source")
      .label(sources.get(selected).cloned().unwrap_or_default())
      .outline()
      .small()
      .dropdown_caret(true)
      .dropdown_menu(move |mut menu, _, _| {
        for (ix, source) in sources.iter().enumerate() {
          let pick = Rc::clone(&pick);
          menu = menu.item(
            PopupMenuItem::new(source.clone())
              .checked(ix == selected)
              .on_click(move |_, window, cx| pick(ix, window, cx)),
          );
        }
        menu
      })
      .into_any_element(),
  )
}

/// Builds the session for a container, or explains why there can't be one.
pub type StartShell = Rc<dyn Fn(Option<&SharedString>, &App) -> Result<TerminalSessionType, SharedString>>;

pub struct ShellPane {
  sources: Vec<SharedString>,
  selected: usize,
  start: StartShell,
  shell: Result<Entity<TerminalView>, SharedString>,
  /// The shell is new, so it takes the keyboard when it first shows.
  wants_focus: bool,
}

impl ShellPane {
  pub fn open(sources: Vec<SharedString>, start: StartShell, cx: &mut App) -> Pane {
    let pane = cx.new(|cx| {
      let mut pane = Self {
        sources,
        selected: 0,
        start,
        shell: Err(SharedString::default()),
        wants_focus: false,
      };
      pane.restart(cx);
      pane
    });
    let reopened = pane.clone();
    Pane::new(pane).on_started(move |cx| {
      reopened.update(cx, |this, cx| {
        if this.shell.is_err() {
          this.restart(cx);
        }
      });
    })
  }

  fn restart(&mut self, cx: &mut Context<'_, Self>) {
    self.shell =
      (self.start)(self.sources.get(self.selected), cx).map(|session| cx.new(|cx| TerminalView::new(session, cx)));
    self.wants_focus = true;
    cx.notify();
  }
}

impl Render for ShellPane {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    if std::mem::take(&mut self.wants_focus)
      && let Ok(shell) = &self.shell
    {
      shell.focus_handle(cx).focus(window, cx);
    }
    let view = cx.entity();
    let picker = source_picker(&self.sources, self.selected, move |ix, _, cx| {
      view.update(cx, |this, cx| {
        this.selected = ix;
        this.restart(cx);
      });
    });
    let body: AnyElement = match &self.shell {
      Ok(shell) => shell.clone().into_any_element(),
      Err(reason) => v_flex()
        .size_full()
        .child(
          message(Icon::new(AppIcon::Terminal), "No shell available", reason.clone(), cx).child(
            Button::new("retry-shell")
              .label("Try again")
              .outline()
              .small()
              .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
          ),
        )
        .into_any_element(),
    };
    v_flex()
      .size_full()
      .when_some(picker, |el, picker| el.child(pane_toolbar(cx).child(picker)))
      .child(div().flex_1().min_h_0().child(body))
  }
}

type LoadText = Rc<dyn Fn(&mut App) -> Task<anyhow::Result<String>>>;

/// Text produced elsewhere, such as `describe` output, that can be searched
/// and copied but not changed.
pub struct TextPane {
  load: LoadText,
  editor: Entity<EditorState>,
  text: Option<Result<(), String>>,
  loading: Task<()>,
}

impl TextPane {
  pub fn open(
    language: &'static str,
    load: impl Fn(&mut App) -> Task<anyhow::Result<String>> + 'static,
    window: &mut Window,
    cx: &mut App,
  ) -> Pane {
    Pane::new(cx.new(|cx| {
      let editor = cx.new(|cx| {
        crate::ui::components::code_editor(language, window, cx)
          .line_number(true)
          .searchable(true)
          .indent_guides(false)
          .soft_wrap(false)
      });
      let mut pane = Self {
        load: Rc::new(load),
        editor,
        text: None,
        loading: Task::ready(()),
      };
      pane.reload(window, cx);
      pane
    }))
  }

  fn reload(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    let text = (self.load)(cx);
    self.loading = cx.spawn_in(window, async move |this, cx| {
      let result = text.await;
      this
        .update_in(cx, |this, window, cx| {
          this.text = Some(match result {
            Ok(text) => {
              this.editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
              Ok(())
            }
            Err(err) => Err(format!("{err:#}")),
          });
          cx.notify();
        })
        .ok();
    });
  }
}

impl Render for TextPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let body: AnyElement = match &self.text {
      None => render_loading("details", cx).into_any_element(),
      Some(Err(err)) => message(
        gpui_kit::component::IconName::CircleX,
        "Couldn't load this",
        err.clone(),
        cx,
      )
      .into_any_element(),
      Some(Ok(())) => Editor::new(&self.editor)
        .size_full()
        .appearance(false)
        .readonly(true)
        .into_any_element(),
    };
    v_flex()
      .size_full()
      .child(
        pane_toolbar(cx)
          .justify_end()
          .child(
            Button::new("find")
              .icon(Icon::new(AppIcon::Search))
              .ghost()
              .small()
              .tooltip("Find")
              .on_click(cx.listener(|this, _, _, cx| {
                this.editor.update(cx, |editor, cx| editor.open_search(false, cx));
              })),
          )
          .child({
            let editor = self.editor.clone();
            Clipboard::new("copy")
              .small()
              .tooltip("Copy all")
              .value_fn(move |_, cx| editor.read(cx).value())
          })
          .child(
            Button::new("reload")
              .icon(Icon::new(AppIcon::Refresh))
              .ghost()
              .small()
              .tooltip("Reload")
              .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
          ),
      )
      .child(div().flex_1().min_h_0().child(body))
  }
}
