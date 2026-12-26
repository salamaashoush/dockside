use std::rc::Rc;

use gpui_kit::component::{
  WindowExt,
  button::{Button, ButtonVariants},
  dialog::DialogFooter,
};
use gpui_kit::{AnyView, App, SharedString, Window, prelude::*, px};

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

/// What every dialog has in common: a title, its buttons in the same places,
/// and Enter and Escape that do what they say.
///
/// Whatever a button runs decides whether the dialog closes, so that one that
/// isn't filled in stays open.
pub struct DialogShell {
  title: SharedString,
  width: f32,
  confirm: Option<(&'static str, Run)>,
  other: Option<(&'static str, Run)>,
  enter_confirms: bool,
}

impl DialogShell {
  pub fn new(title: impl Into<SharedString>) -> Self {
    Self {
      title: title.into(),
      width: 520.,
      confirm: None,
      other: None,
      enter_confirms: false,
    }
  }

  #[must_use]
  pub fn width(mut self, width: f32) -> Self {
    self.width = width;
    self
  }

  /// The button the dialog is there for. Without one, there is only Close.
  #[must_use]
  pub fn confirm(mut self, label: &'static str, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
    self.confirm = Some((label, Rc::new(run)));
    self
  }

  /// A second thing to do with what was filled in.
  #[must_use]
  pub fn other(mut self, label: &'static str, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
    self.other = Some((label, Rc::new(run)));
    self
  }

  /// Enter confirms. For short forms, where nobody presses it for anything
  /// else.
  #[must_use]
  pub fn enter_confirms(mut self) -> Self {
    self.enter_confirms = true;
    self
  }

  pub fn show(self, content: impl Into<AnyView>, window: &mut Window, cx: &mut App) {
    let content = content.into();
    window.open_dialog(cx, move |dialog, _, _| {
      let on_enter = self
        .confirm
        .as_ref()
        .filter(|_| self.enter_confirms)
        .map(|(_, run)| Rc::clone(run));
      let button = |id: &'static str, (label, run): &(&'static str, Run)| {
        let run = Rc::clone(run);
        Button::new(id)
          .label(*label)
          .on_click(move |_, window, cx| run(window, cx))
      };
      let confirm = self.confirm.as_ref();
      let confirm = confirm.map(|confirm| button("confirm", confirm).primary());
      let dismiss = if self.confirm.is_some() { "Cancel" } else { "Close" };
      dialog
        .title(self.title.clone())
        .w(px(self.width))
        .child(content.clone())
        // By default Enter closes a dialog, and with it whatever was typed.
        .on_ok(move |_, window, cx| {
          if let Some(run) = &on_enter {
            run(window, cx);
          }
          false
        })
        .footer(
          DialogFooter::new()
            .child(
              Button::new("dismiss")
                .label(dismiss)
                .outline()
                .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .children(self.other.as_ref().map(|other| button("other", other).outline()))
            .children(confirm),
        )
    });
  }
}
