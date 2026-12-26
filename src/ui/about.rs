use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::{ActiveTheme, Sizable, button::Button, h_flex, v_flex};
use gpui_kit::{App, Context, FontWeight, ImageSource, Render, Resource, Window, div, img, prelude::*, rems};

use super::shell::DialogShell;

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

struct About;

fn version() -> String {
  let version = env!("CARGO_PKG_VERSION");
  format!(
    "Dockside {version} ({} {})",
    std::env::consts::OS,
    std::env::consts::ARCH
  )
}

impl Render for About {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let link = |id: &'static str, label: &'static str, path: &'static str| {
      Button::new(id)
        .label(label)
        .outline()
        .small()
        .on_click(move |_, _, cx| cx.open_url(&format!("{REPOSITORY}{path}")))
    };
    v_flex()
      .items_center()
      .gap_4()
      .py_4()
      .child(img(ImageSource::Resource(Resource::Embedded("icon.png".into()))).size(rems(5.)))
      .child(
        v_flex()
          .items_center()
          .gap_1()
          .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Dockside"))
          .child(
            h_flex()
              .gap_1()
              .text_sm()
              .text_color(cx.theme().muted_foreground)
              .child(concat!("Version ", env!("CARGO_PKG_VERSION")))
              .child(
                Clipboard::new("copy-version")
                  .xsmall()
                  .tooltip("Copy for a bug report")
                  .value(version()),
              ),
          ),
      )
      .child(
        h_flex()
          .gap_2()
          .child(link("whats-new", "What's new", "/releases"))
          .child(link("report", "Report a problem", "/issues/new"))
          .child(link("source", "Source code", "")),
      )
  }
}

pub fn open_about(window: &mut Window, cx: &mut App) {
  let about = cx.new(|_| About);
  DialogShell::new("About").width(420.).show(about, window, cx);
}
