//! The top of every page: what it is, and on the right what it is about, such
//! as an engine or a cluster.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex};
use gpui_kit::{App, Context, Div, FontWeight, IntoElement, SharedString, Window, div, prelude::*, px, rems};

use super::{PAGE_INSET, Tone, status_dot};
use crate::assets::AppIcon;
use crate::services;
use crate::state::{CurrentView, docker_state};

pub fn page_header(title: impl Into<SharedString>, about: impl IntoElement) -> Div {
  h_flex()
    .w_full()
    .h(rems(3.))
    .flex_shrink_0()
    .justify_between()
    .gap_4()
    .px(px(PAGE_INSET))
    .child(
      div()
        .min_w_0()
        .truncate()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .child(title.into()),
    )
    .child(div().flex_shrink_0().child(about))
}

type Menu = Box<dyn Fn(PopupMenu, &mut Window, &mut Context<'_, PopupMenu>) -> PopupMenu>;

/// One thing a page can be about, and the others to choose from.
pub struct Scope {
  id: &'static str,
  /// What screen readers say before the name.
  kind: &'static str,
  name: SharedString,
  icon: Option<AppIcon>,
  tone: Option<Tone>,
  menu: Menu,
}

impl Scope {
  pub fn new(
    id: &'static str,
    kind: &'static str,
    name: impl Into<SharedString>,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<'_, PopupMenu>) -> PopupMenu + 'static,
  ) -> Self {
    Self {
      id,
      kind,
      name: name.into(),
      icon: None,
      tone: None,
      menu: Box::new(menu),
    }
  }

  #[must_use]
  pub fn icon(mut self, icon: AppIcon) -> Self {
    self.icon = Some(icon);
    self
  }

  /// Whether it can be reached.
  #[must_use]
  pub fn tone(mut self, tone: Tone) -> Self {
    self.tone = Some(tone);
    self
  }

  fn render(self, cx: &App) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let icon = self.icon.map(|icon| Icon::new(icon).small().text_color(muted));
    Button::new(self.id)
      .ghost()
      .small()
      .accessibility_label(format!("{}: {}", self.kind, self.name))
      .tooltip(self.kind)
      .child(
        h_flex()
          .gap_2()
          .children(icon)
          .child(div().max_w(rems(14.)).truncate().child(self.name))
          .children(self.tone.map(|tone| status_dot(tone, cx))),
      )
      .dropdown_caret(true)
      .dropdown_menu(self.menu)
  }
}

/// What a page is about, from the widest to the narrowest, as one control.
pub fn scopes(scopes: impl IntoIterator<Item = Scope>, cx: &App) -> Div {
  let border = cx.theme().border;
  let parts = scopes.into_iter().enumerate();
  h_flex()
    .border_1()
    .border_color(border)
    .rounded(cx.theme().radius)
    .children(parts.map(|(ix, scope)| {
      h_flex()
        .when(ix > 0, |el| el.border_l_1().border_color(border))
        .child(scope.render(cx))
    }))
}

/// The cluster and, on pages that keep to one, the namespace.
pub fn cluster_scopes(has_namespace: bool, cx: &App) -> Div {
  let state = docker_state(cx).read(cx);
  let tone = if state.k8s_error.is_some() {
    Tone::Danger
  } else if state.k8s_available {
    Tone::Success
  } else {
    Tone::Neutral
  };
  let current = state.current_kube_context_name();
  let clusters: Vec<String> = state.kube_contexts.iter().map(|context| context.name.clone()).collect();
  let name = current.clone().unwrap_or_else(|| "No cluster".into());
  let cluster = Scope::new("cluster", "Cluster", name, move |menu, _, _| {
    let menu = clusters.iter().fold(menu.scrollable(true), |menu, name| {
      let chosen = name.clone();
      menu.item(
        PopupMenuItem::new(name.clone())
          .checked(current.as_ref() == Some(name))
          .on_click(move |_, _, cx| services::set_kube_context(chosen.clone(), cx)),
      )
    });
    menu
      .separator()
      .item(PopupMenuItem::new("Manage clusters…").on_click(|_, _, cx| {
        services::set_view(CurrentView::Clusters, cx);
      }))
  });

  let selected = state.selected_namespace.clone();
  let namespaces = state.namespaces.clone();
  let label = |name: &str| match name {
    "all" => "All namespaces".to_string(),
    name => name.to_string(),
  };
  let namespace = Scope::new("namespace", "Namespace", label(&selected), move |menu, _, _| {
    let item = |name: &str| {
      let chosen = name.to_string();
      PopupMenuItem::new(label(name))
        .checked(selected == name)
        .on_click(move |_, _, cx| services::set_namespace(chosen.clone(), cx))
    };
    let menu = menu.scrollable(true).item(item("all")).separator();
    namespaces.iter().fold(menu, |menu, name| menu.item(item(name)))
  });
  let cluster = cluster.icon(AppIcon::Kubernetes).tone(tone);
  scopes(
    [Some(cluster), has_namespace.then_some(namespace)]
      .into_iter()
      .flatten(),
    cx,
  )
}
