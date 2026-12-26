use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarItem, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::Button, h_flex, v_flex};
use gpui_kit::{App, IntoElement, Window, div, prelude::*, px, rems};

use super::pages::{self, Page, Place};
use super::{dashboard, finder};
use crate::assets::AppIcon;
use crate::keybindings::{CONTEXT, OpenFinder};
use crate::services;
use crate::state::{CurrentView, docker_state};

/// Relative to the font size, so labels keep fitting when the UI is zoomed.
const WIDTH: f32 = 13.5;
/// Keeps the window's own buttons clear on macOS.
const TITLE_BAR: f32 = if cfg!(target_os = "macos") { 28. } else { 4. };

fn item(page: Page, current: CurrentView, cx: &App) -> SidebarMenuItem {
  let view = page.view;
  let item = SidebarMenuItem::new(page.name)
    .active(page.covers(current))
    .icon(page.icon)
    .on_click(move |_, _, cx| services::set_view(view, cx));
  let problems = if view == CurrentView::Dashboard {
    dashboard::problem_count(cx)
  } else {
    0
  };
  if problems == 0 {
    return item;
  }
  item.suffix(move |_, cx| {
    div()
      .px_1p5()
      .rounded_full()
      .bg(cx.theme().danger.opacity(0.2))
      .text_xs()
      .text_color(cx.theme().danger)
      .child(problems.to_string())
  })
}

pub fn render(window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
  let current = docker_state(cx).read(cx).current_view;
  let mut pages = pages::available(cx);
  let footer = pages.extract_if(.., |page| page.place == Place::Footer);
  let footer = SidebarMenu::new().children(footer.map(|page| item(page, current, cx)));
  let mut groups = Vec::new();
  for heading in pages::HEADINGS {
    let menu: Vec<_> = pages
      .extract_if(.., |page| page.place == Place::Sidebar(heading))
      .map(|page| item(page, current, cx))
      .collect();
    if !menu.is_empty() {
      groups.push(SidebarGroup::new(heading).child(SidebarMenu::new().gap(px(2.)).children(menu)));
    }
  }
  let find = Button::new("find")
    .outline()
    .small()
    .w_full()
    .tooltip("Find a resource, page or command")
    .on_click(|_, window, cx| finder::open(window, cx))
    .child(
      h_flex()
        .w_full()
        .gap_2()
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(AppIcon::Search).small())
        .child(div().flex_1().text_left().child("Find…"))
        .children(Kbd::binding_for_action(&OpenFinder, Some(CONTEXT), window).map(|key| key.appearance(false))),
    );
  let footer = footer.render("sidebar-footer", window, cx).into_any_element();
  Sidebar::new("app-sidebar")
    .w(rems(WIDTH))
    .collapsible(false)
    .header(v_flex().w_full().child(div().h(px(TITLE_BAR))).child(find))
    .children(groups)
    .footer(
      div()
        .w_full()
        .pt_2()
        .border_t_1()
        .border_color(cx.theme().sidebar_border)
        .child(footer),
    )
}
