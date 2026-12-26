//! Shells in a container, pod or machine: several at once, in tabs or side by
//! side.

use std::rc::Rc;

use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::{
  ActiveTheme, Icon, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{
  AnyElement, App, Context, Div, Entity, Focusable, Render, SharedString, Stateful, Subscription, Window, div,
  prelude::*, px, rems,
};

use super::panes::{pane_toolbar, source_picker};
use super::{Pane, message};
use crate::assets::AppIcon;
use crate::keybindings::OpenTerminal;
use crate::services;
use crate::terminal::{ShellOptions, TerminalSessionType, TerminalView, WantsDebugShell};

/// Builds the session for a container, or explains why there can't be one.
pub type StartShell = Rc<dyn Fn(Option<&SharedString>, &App) -> Result<TerminalSessionType, SharedString>>;

/// Shells beside each other don't get narrower than this.
const NARROWEST: f32 = 200.;
const TEXT_SIZES: std::ops::RangeInclusive<f32> = 8.0..=32.0;

struct Shell {
  view: Entity<TerminalView>,
  _events: [Subscription; 2],
}

struct Tab {
  number: usize,
  /// Says how it differs from others, such as `root`.
  kind: Option<&'static str>,
  /// From left to right. Never empty.
  shells: Vec<Shell>,
  active: usize,
}

pub struct ShellPane {
  /// What the shells are in, as other parts of the app call it.
  place: String,
  sources: Vec<SharedString>,
  selected: usize,
  start: StartShell,
  is_root: bool,
  tabs: Vec<Tab>,
  current: usize,
  opened: usize,
  /// Why there is no shell.
  problem: Option<SharedString>,
  /// A shell is new, so it takes the keyboard when it first shows.
  wants_focus: bool,
}

impl ShellPane {
  pub fn open(place: String, sources: Vec<SharedString>, start: StartShell, cx: &mut App) -> Pane {
    let pane = cx.new(|cx| {
      let mut pane = Self {
        place,
        sources,
        selected: 0,
        start,
        is_root: false,
        tabs: Vec::new(),
        current: 0,
        opened: 0,
        problem: None,
        wants_focus: false,
      };
      let options = pane.asked_for(cx).unwrap_or_default();
      pane.open_tab(options, cx);
      pane
    });
    let reopened = pane.clone();
    Pane::new(pane).on_started(move |cx| {
      reopened.update(cx, |this, cx| {
        if this.tabs.is_empty() {
          this.open_tab(this.options(), cx);
        }
      });
    })
  }

  fn options(&self) -> ShellOptions {
    ShellOptions {
      is_root: self.is_root,
      ..ShellOptions::default()
    }
  }

  /// The folder something else asked to open a shell in.
  fn asked_for(&self, cx: &mut App) -> Option<ShellOptions> {
    let folder = services::take_requested_folder(&self.place, cx)?;
    Some(ShellOptions {
      folder: Some(folder),
      ..self.options()
    })
  }

  fn shell(&mut self, options: ShellOptions, cx: &mut Context<'_, Self>) -> Option<Shell> {
    let session = (self.start)(self.sources.get(self.selected), cx);
    match session {
      Ok(session) => {
        let session = session.with(options);
        let view = cx.new(|cx| TerminalView::new(session, cx));
        self.problem = None;
        self.wants_focus = true;
        Some(Shell {
          _events: [
            // Its title may have changed.
            cx.observe(&view, |_, _, cx| cx.notify()),
            cx.subscribe(&view, |this, _, _: &WantsDebugShell, cx| this.open_debug(cx)),
          ],
          view,
        })
      }
      Err(problem) => {
        self.problem = Some(problem);
        None
      }
    }
  }

  fn open_tab(&mut self, options: ShellOptions, cx: &mut Context<'_, Self>) {
    let kind = match (options.is_debug, options.is_root) {
      (true, _) => Some("debug"),
      (_, true) => Some("root"),
      _ => None,
    };
    if let Some(shell) = self.shell(options, cx) {
      self.opened += 1;
      self.tabs.push(Tab {
        number: self.opened,
        kind,
        shells: vec![shell],
        active: 0,
      });
      self.current = self.tabs.len() - 1;
    }
    cx.notify();
  }

  fn open_debug(&mut self, cx: &mut Context<'_, Self>) {
    let options = ShellOptions {
      is_debug: true,
      ..ShellOptions::default()
    };
    self.open_tab(options, cx);
  }

  fn split(&mut self, cx: &mut Context<'_, Self>) {
    let shell = self.shell(self.options(), cx);
    if let (Some(shell), Some(tab)) = (shell, self.tabs.get_mut(self.current)) {
      tab.shells.insert(tab.active + 1, shell);
      tab.active += 1;
    }
    cx.notify();
  }

  fn close_tab(&mut self, ix: usize, cx: &mut Context<'_, Self>) {
    self.tabs.remove(ix);
    if ix < self.current || self.current == self.tabs.len() {
      self.current = self.current.saturating_sub(1);
    }
    self.wants_focus = true;
    cx.notify();
  }

  /// Close the marked one of several beside each other.
  fn close_shell(&mut self, cx: &mut Context<'_, Self>) {
    let Some(tab) = self.tabs.get_mut(self.current) else {
      return;
    };
    if tab.shells.len() == 1 {
      self.close_tab(self.current, cx);
      return;
    }
    tab.shells.remove(tab.active);
    tab.active = tab.active.min(tab.shells.len() - 1);
    self.wants_focus = true;
    cx.notify();
  }

  fn active(&self) -> Option<&Entity<TerminalView>> {
    let tab = self.tabs.get(self.current)?;
    tab.shells.get(tab.active).map(|shell| &shell.view)
  }

  fn render_tab(&self, ix: usize, tab: &Tab, cx: &mut Context<'_, Self>) -> Stateful<Div> {
    let theme = cx.theme();
    let is_current = ix == self.current;
    let title = tab.shells.get(tab.active).and_then(|shell| shell.view.read(cx).title());
    let name = title.unwrap_or_else(|| format!("Shell {}", tab.number).into());
    let (hover, active, muted) = (theme.list_hover, theme.list_active, theme.muted_foreground);
    h_flex()
      .id(("shell-tab", tab.number))
      .group("shell-tab")
      .role(gpui_kit::Role::Tab)
      .aria_label(name.clone())
      .flex_shrink_0()
      .max_w(rems(14.))
      .gap_1p5()
      .pl_2()
      .pr_1()
      .py_0p5()
      .rounded(theme.radius)
      .text_sm()
      .cursor_pointer()
      .when_else(
        is_current,
        |el| el.bg(active),
        |el| el.text_color(muted).hover(move |el| el.bg(hover)),
      )
      .child(div().truncate().child(name))
      .children(
        tab
          .kind
          .map(|kind| div().text_xs().text_color(theme.warning).child(kind)),
      )
      .child(
        Button::new(("close-shell", tab.number))
          .icon(IconName::Close)
          .ghost()
          .xsmall()
          .tooltip("Close")
          .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.close_tab(ix, cx);
          })),
      )
      .on_click(cx.listener(move |this, _, _, cx| {
        this.current = ix;
        this.wants_focus = true;
        cx.notify();
      }))
  }

  fn render_toolbar(&self, cx: &mut Context<'_, Self>) -> Div {
    let view = cx.entity();
    let picker = source_picker(&self.sources, self.selected, move |ix, _, cx| {
      view.update(cx, |this, cx| {
        this.selected = ix;
        this.open_tab(this.options(), cx);
      });
    });
    let tabs = self.tabs.iter().enumerate();
    let tabs: Vec<_> = tabs.map(|(ix, tab)| self.render_tab(ix, tab, cx)).collect();
    pane_toolbar(cx)
      .children(picker)
      .child(
        h_flex()
          .id("shell-tabs")
          .flex_1()
          .min_w_0()
          .gap_1()
          .overflow_x_scroll()
          .children(tabs)
          .child(
            Button::new("new-shell")
              .icon(Icon::new(AppIcon::Plus))
              .ghost()
              .small()
              .tooltip("New shell")
              .on_click(cx.listener(|this, _, _, cx| this.open_tab(this.options(), cx))),
          ),
      )
      .when(
        self.tabs.get(self.current).is_some_and(|tab| tab.shells.len() > 1),
        |el| {
          el.child(
            Button::new("close-part")
              .icon(IconName::PanelRightClose)
              .ghost()
              .small()
              .tooltip("Close the marked shell")
              .on_click(cx.listener(|this, _, _, cx| this.close_shell(cx))),
          )
        },
      )
      .when(!self.tabs.is_empty(), |el| {
        el.child(
          Button::new("split-shell")
            .icon(IconName::PanelRight)
            .ghost()
            .small()
            .tooltip("Another shell beside it")
            .on_click(cx.listener(|this, _, _, cx| this.split(cx))),
        )
        .child(
          Button::new("find-in-shell")
            .icon(Icon::new(AppIcon::Search))
            .ghost()
            .small()
            .tooltip("Find")
            .on_click(cx.listener(|this, _, window, cx| {
              if let Some(shell) = this.active() {
                shell.update(cx, |shell, cx| shell.toggle_search(window, cx));
              }
            })),
        )
      })
      .child(self.render_menu(cx))
  }

  fn render_menu(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    let view = cx.entity();
    let session = (self.start)(self.sources.get(self.selected), cx).ok();
    let can_be_root = session.as_ref().is_some_and(TerminalSessionType::can_be_root);
    let can_debug = session.as_ref().is_some_and(TerminalSessionType::can_debug);
    Button::new("shell-options")
      .icon(IconName::Ellipsis)
      .ghost()
      .small()
      .tooltip("Options")
      .dropdown_menu(move |mut menu, _, cx| {
        let this = view.read(cx);
        let item = |label: &'static str, run: fn(&mut Self, &mut Context<'_, Self>)| {
          let view = view.clone();
          PopupMenuItem::new(label).on_click(move |_, _, cx| view.update(cx, run))
        };
        if can_be_root {
          let as_root = item("New shells as root", |this, cx| {
            this.is_root = !this.is_root;
            cx.notify();
          });
          menu = menu.item(as_root.checked(this.is_root));
        }
        if can_debug {
          menu = menu.item(item("New debug shell", Self::open_debug));
        }
        if can_be_root || can_debug {
          menu = menu.separator();
        }
        menu
          .item(item("Clear", |this, cx| {
            if let Some(shell) = this.active() {
              shell.read(cx).clear();
            }
          }))
          .item(item("Copy all output", |this, cx| {
            if let Some(shell) = this.active() {
              shell.update(cx, |shell, cx| shell.copy_all(cx));
            }
          }))
          .separator()
          .item(item("Larger text", |_, cx| change_text_size(1., cx)))
          .item(item("Smaller text", |_, cx| change_text_size(-1., cx)))
      })
  }

  fn render_shells(tab: &Tab, cx: &mut Context<'_, Self>) -> AnyElement {
    let count = tab.shells.len();
    if let [shell] = tab.shells.as_slice() {
      return shell.view.clone().into_any_element();
    }
    let theme = cx.theme();
    let (border, accent) = (theme.border, theme.primary);
    let shells = tab.shells.iter().enumerate().map(|(ix, shell)| {
      let is_active = ix == tab.active;
      resizable_panel().size_range(px(NARROWEST)..px(4000.)).child(
        div()
          .id(("shell", ix))
          .size_full()
          .border_t_2()
          .border_color(if is_active { accent } else { border })
          .child(shell.view.clone())
          .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
            if let Some(tab) = this.tabs.get_mut(this.current)
              && tab.active != ix
              && ix < tab.shells.len()
            {
              tab.active = ix;
              cx.notify();
            }
          })),
      )
    });
    // Another number of shells is another layout.
    h_resizable(SharedString::from(format!("shells-{}-{count}", tab.number)))
      .children(shells)
      .into_any_element()
  }
}

fn change_text_size(by: f32, cx: &mut App) {
  services::change_settings(cx, |settings| {
    let size = settings.terminal_font_size + by;
    settings.terminal_font_size = size.clamp(*TEXT_SIZES.start(), *TEXT_SIZES.end());
  });
}

impl Render for ShellPane {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    if let Some(options) = self.asked_for(cx) {
      self.open_tab(options, cx);
    }
    if std::mem::take(&mut self.wants_focus)
      && let Some(shell) = self.active()
    {
      shell.focus_handle(cx).focus(window, cx);
    }
    let body: AnyElement = if let Some(tab) = self.tabs.get(self.current) {
      Self::render_shells(tab, cx)
    } else {
      let (title, text) = match &self.problem {
        Some(problem) => ("No shell available", problem.clone()),
        None => ("No shell is open", "Closing a tab ends what runs in it.".into()),
      };
      message(Icon::new(AppIcon::Terminal), title, text, cx)
        .child(
          Button::new("retry-shell")
            .label(if self.problem.is_some() {
              "Try again"
            } else {
              "New shell"
            })
            .outline()
            .small()
            .on_click(cx.listener(|this, _, _, cx| this.open_tab(this.options(), cx))),
        )
        .into_any_element()
    };
    v_flex()
      .size_full()
      // The key that opens a terminal opens another one here.
      .on_action(cx.listener(|this, _: &OpenTerminal, _, cx| this.open_tab(this.options(), cx)))
      .child(self.render_toolbar(cx))
      .child(div().flex_1().min_h_0().child(body))
  }
}
