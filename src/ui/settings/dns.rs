//! Whether local DNS works, and the containers it has names for.

use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Sizable, button::Button, h_flex};
use gpui_kit::{AnyElement, App, Div, SharedString, div, prelude::*};

use crate::services;
use crate::state::settings_state;
use crate::ui::components::{Tone, form_row, form_rows, status_dot};
use crate::ui::destructive::{Prompt, confirm};

/// The section that can't change while local DNS runs.
pub const PORTS: &str = "Names and ports";

fn state(is_good: bool, text: impl Into<SharedString>, cx: &App) -> AnyElement {
  let tone = if is_good { Tone::Success } else { Tone::Neutral };
  h_flex()
    .gap_2()
    .text_sm()
    .child(status_dot(tone, cx))
    .child(text.into())
    .into_any_element()
}

fn installed(is_installed: bool, cx: &App) -> AnyElement {
  let text = if is_installed { "Installed" } else { "Not installed" };
  state(is_installed, text, cx)
}

pub fn render_status(cx: &App) -> Div {
  let is_enabled = settings_state(cx).read(cx).settings.dns_enabled;
  let (dns, proxy) = (services::dns::manager(cx), services::proxy::manager(cx));
  let switch = Switch::new("Local DNS")
    .accessibility_label("Local DNS")
    .checked(is_enabled)
    .on_click(|on: &bool, _, cx| {
      if *on {
        services::enable_local_dns(cx);
      } else {
        services::disable_local_dns(cx);
      }
    });
  let resolver = match dns.bound_port() {
    Some(port) => {
      let named = dns
        .route_map()
        .map_or(0, |routes| routes.read().distinct_container_count());
      let containers = if named == 1 { "container" } else { "containers" };
      state(true, format!("Knows {named} {containers}, on port {port}"), cx)
    }
    None => state(false, "Off", cx),
  };
  let web = match proxy.bound_ports() {
    Some((plain, Some(secure))) => state(true, format!("Ports {plain} and {secure}"), cx),
    Some((plain, None)) => state(true, format!("Port {plain}"), cx),
    None => state(false, "Off", cx),
  };
  let repair = Button::new("repair-dns")
    .label("Repair")
    .outline()
    .small()
    .on_click(|_, _, cx| services::repair_local_dns(cx));
  let uninstall = Button::new("uninstall-dns")
    .label("Uninstall…")
    .outline()
    .small()
    .on_click(|_, window, cx| {
      let prompt = Prompt {
        title: "Uninstall local DNS?".into(),
        consequence: "Its names stop working, and its certificate is no longer trusted.".into(),
        action: "Uninstall",
      };
      confirm(prompt, window, cx, |_, cx| services::uninstall_local_dns(cx));
    });
  let mut rows = vec![
    form_row(
      "Names for containers",
      "Reach every container by name, over HTTPS too. Turning it on asks for your password once.",
      switch.into_any_element(),
      cx,
    ),
    form_row("Name server", "", resolver, cx),
    form_row("Web proxy", "", web, cx),
    form_row(
      "Certificate",
      "Lets browsers trust these names over HTTPS.",
      installed(services::is_local_ca_installed(), cx),
      cx,
    ),
    form_row(
      "Addresses without a port",
      "Sends ports 80 and 443 to the web proxy.",
      installed(services::has_low_ports_grant(), cx),
      cx,
    ),
  ];
  if is_enabled || services::is_local_ca_installed() || services::has_low_ports_grant() {
    rows.push(form_row(
      "Installation",
      "",
      h_flex().gap_2().child(repair).child(uninstall).into_any_element(),
      cx,
    ));
  }
  let card = form_rows("Local DNS", rows, cx);
  card.when(proxy.restart_required(), |el| {
    el.child(
      div()
        .text_sm()
        .text_color(cx.theme().warning)
        .child("Restart Dockside to use addresses without a port."),
    )
  })
}

pub fn render_routes(cx: &App) -> Option<Div> {
  let routes = services::dns::manager(cx).route_map()?;
  let routes = routes.read().route_summaries();
  if routes.is_empty() {
    return None;
  }
  let theme = cx.theme();
  let rows = routes.into_iter().map(|(name, target)| {
    h_flex()
      .px_3()
      .py_2()
      .gap_4()
      .justify_between()
      .text_sm()
      .child(div().min_w_0().truncate().child(name))
      .child(
        div()
          .flex_shrink_0()
          .font_family(theme.mono_font_family.clone())
          .text_color(theme.muted_foreground)
          .child(target),
      )
  });
  Some(form_rows("Names in use", rows.collect(), cx))
}
