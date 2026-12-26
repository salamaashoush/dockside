//! What detail panes have in common, and read-only text.

use std::rc::Rc;

use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{
  ActiveTheme, Icon, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{AnyElement, App, Context, Div, Entity, Render, SharedString, Task, Window, div, prelude::*};

use super::{Pane, message};
use crate::assets::AppIcon;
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
