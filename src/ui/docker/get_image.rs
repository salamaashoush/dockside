//! Pulls an image, found by searching Docker Hub or by its full name.

use std::time::Duration;

use dockside_core::docker::RegistrySearchResult;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::{AnyElement, App, Context, Entity, Render, Subscription, Task, Window, div, prelude::*, rems};

use crate::services;
use crate::state::settings_state;
use crate::ui::components::{choice_field, form_field, render_loading, text_field};
use crate::ui::shell::DialogShell;

/// Docker Hub limits how often it answers, so typing has to stop first.
const TYPED: Duration = Duration::from_millis(400);

const PLATFORMS: [&str; 3] = ["This computer's", "linux/amd64", "linux/arm64"];

type Found = Result<Vec<RegistrySearchResult>, String>;

/// What to look for on Docker Hub, unless `image` is elsewhere.
fn search_term(image: &str) -> Option<String> {
  let name = image.trim().split('@').next().unwrap_or_default();
  let (path, last) = name.rsplit_once('/').map_or(("", name), |(path, last)| (path, last));
  let host = path.split('/').next().unwrap_or_default();
  if host.contains(['.', ':']) || host == "localhost" {
    return None;
  }
  let last = last.split(':').next().unwrap_or_default();
  let term = if path.is_empty() {
    last.to_string()
  } else {
    format!("{path}/{last}")
  };
  (term.len() > 1).then_some(term)
}

struct GetImage {
  name: Entity<InputState>,
  platform: usize,
  /// The platform from the settings, when it isn't one of the usual.
  other_platform: Option<String>,
  term: Option<String>,
  found: Option<Found>,
  search: Task<()>,
  _typed: Subscription,
}

impl GetImage {
  fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let name = cx.new(|cx| InputState::new(window, cx).placeholder("postgres"));
    // The dialog takes the focus when it opens.
    let first = name.clone();
    window.defer(cx, move |window, cx| {
      first.update(cx, |input, cx| input.focus(window, cx));
    });
    let preferred = settings_state(cx).read(cx).settings.default_pull_platform.clone();
    let known = PLATFORMS.iter().position(|platform| *platform == preferred);
    let other_platform = (known.is_none() && !preferred.is_empty()).then_some(preferred);
    Self {
      platform: known.unwrap_or(if other_platform.is_some() { PLATFORMS.len() } else { 0 }),
      other_platform,
      term: None,
      found: None,
      search: Task::ready(()),
      _typed: cx.subscribe(&name, |this, _, event, cx| {
        if matches!(event, InputEvent::Change) {
          this.follow(cx);
        }
      }),
      name,
    }
  }

  /// Search for what is typed, once typing stops.
  fn follow(&mut self, cx: &mut Context<'_, Self>) {
    let term = search_term(&self.name.read(cx).value());
    // One that was picked from the list is not a new search.
    let is_listed = matches!((&self.found, &term), (Some(Ok(found)), Some(term))
      if found.iter().any(|image| image.name == *term));
    if term == self.term || is_listed {
      cx.notify();
      return;
    }
    self.term.clone_from(&term);
    self.found = None;
    self.search = match term {
      None => Task::ready(()),
      Some(term) => cx.spawn(async move |this, cx| {
        cx.background_executor().timer(TYPED).await;
        let Ok(found) = this.update(cx, |_, cx| services::search_images(term, cx)) else {
          return;
        };
        let found = found.await.map_err(|err| format!("{err:#}"));
        this
          .update(cx, |this, cx| {
            this.found = Some(found);
            cx.notify();
          })
          .ok();
      }),
    };
    cx.notify();
  }

  fn chosen(&self, cx: &App) -> Option<(String, Option<String>)> {
    let name = self.name.read(cx).value().trim().to_string();
    let platform = match self.platform {
      0 => None,
      ix => PLATFORMS
        .get(ix)
        .map(ToString::to_string)
        .or_else(|| self.other_platform.clone()),
    };
    (!name.is_empty()).then_some((name, platform))
  }

  fn render_found(&self, cx: &mut Context<'_, Self>) -> AnyElement {
    let note = |text: String, cx: &App| {
      div()
        .p_3()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
    };
    let typed = self.name.read(cx).value();
    let found = match (&self.term, &self.found) {
      (None, _) if typed.trim().len() > 1 => {
        return note("Pull gets this from the registry it names.".into(), cx);
      }
      (None, _) => return note("Type what you're looking for.".into(), cx),
      (_, None) => return render_loading("images", cx).into_any_element(),
      (_, Some(Err(why))) => {
        return note(format!("Searching didn't work, but full names still do. {why}"), cx);
      }
      (_, Some(Ok(found))) if found.is_empty() => {
        return note("Docker Hub has none with this name.".into(), cx);
      }
      (_, Some(Ok(found))) => found,
    };
    let picked = search_term(&typed);
    let rows: Vec<_> = found
      .iter()
      .enumerate()
      .map(|(ix, image)| self.render_image(ix, image, picked.as_ref() == Some(&image.name), cx))
      .collect();
    div()
      .size_full()
      .overflow_y_scrollbar()
      .child(v_flex().children(rows))
      .into_any_element()
  }

  fn render_image(
    &self,
    ix: usize,
    image: &RegistrySearchResult,
    is_picked: bool,
    cx: &mut Context<'_, Self>,
  ) -> AnyElement {
    let theme = cx.theme();
    let (muted, hover, active) = (theme.muted_foreground, theme.list_hover, theme.list_active);
    let name = image.name.clone();
    let publisher = if image.official { "Official, " } else { "" };
    let input = self.name.clone();
    v_flex()
      .id(("image", ix))
      .role(gpui_kit::Role::Button)
      .aria_label(name.clone())
      .px_3()
      .py_2()
      .border_b_1()
      .border_color(theme.border)
      .cursor_pointer()
      .when_else(is_picked, |el| el.bg(active), |el| el.hover(move |el| el.bg(hover)))
      .child(
        h_flex()
          .justify_between()
          .gap_2()
          .text_sm()
          .child(div().min_w_0().truncate().child(name.clone()))
          .child(
            div()
              .flex_shrink_0()
              .text_xs()
              .text_color(muted)
              .child(format!("{publisher}{} stars", image.stars)),
          ),
      )
      .when(!image.description.is_empty(), |el| {
        el.child(
          div()
            .text_xs()
            .text_color(muted)
            .truncate()
            .child(image.description.clone()),
        )
      })
      .on_click(move |_, window, cx| {
        input.update(cx, |input, cx| {
          input.set_value(name.clone(), window, cx);
          input.focus(window, cx);
        });
      })
      .into_any_element()
  }
}

impl Render for GetImage {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let mut platforms = PLATFORMS.to_vec();
    if self.other_platform.is_some() {
      platforms.push("From settings");
    }
    let form = cx.weak_entity();
    let hint = "Add a tag for a certain version, as in postgres:17-alpine.";
    let (border, radius) = (cx.theme().border, cx.theme().radius);
    let found = div()
      .h(rems(18.))
      .border_1()
      .border_color(border)
      .rounded(radius)
      .overflow_hidden()
      .child(self.render_found(cx));
    v_flex()
      .gap_4()
      .child(text_field("Image", &self.name, Some(hint), cx))
      .child(form_field("On Docker Hub", found, None, cx))
      .child(choice_field(
        "Platform",
        &platforms,
        self.platform,
        self.other_platform.as_deref(),
        cx,
        move |ix, _, cx| {
          form
            .update(cx, |form, cx| {
              form.platform = ix;
              cx.notify();
            })
            .ok();
        },
      ))
  }
}

pub fn open_get_image(window: &mut Window, cx: &mut App) {
  let form = cx.new(|cx| GetImage::new(window, cx));
  let filled_in = form.clone();
  DialogShell::new("Pull an image")
    .width(600.)
    .confirm("Pull", move |window, cx| {
      if let Some((image, platform)) = filled_in.read(cx).chosen(cx) {
        window.close_dialog(cx);
        services::pull_image(image, platform, cx);
      }
    })
    .enter_confirms()
    .show(form, window, cx);
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_what_docker_hub_may_have_is_searched() {
    let term = |image: &str| search_term(image);
    assert_eq!(term("postgres:17-alpine").as_deref(), Some("postgres"));
    assert_eq!(term(" acme/web@sha256:12 ").as_deref(), Some("acme/web"));
    for elsewhere in [
      "registry.example.com/web",
      "localhost:5000/web",
      "localhost/web",
      "",
      "p",
    ] {
      assert_eq!(term(elsewhere), None, "{elsewhere}");
    }
  }
}
