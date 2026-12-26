//! What the Info tab is made of: tiles, facts, related things and pairs.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, h_flex, v_flex};
use gpui_kit::{App, Div, FontWeight, IntoElement, Role, SharedString, Stateful, Window, div, prelude::*, rems};

use super::detail::{pane_scroll, section_title};
use crate::assets::AppIcon;
use crate::ui::components::{Tone, status_dot};

/// Rows beyond this wait behind a button.
const ROWS_SHOWN: usize = 8;

pub type Open = Rc<dyn Fn(&mut App)>;

/// A labelled value.
#[derive(Clone)]
pub struct Fact {
  label: &'static str,
  value: SharedString,
  open: Option<Open>,
}

impl Fact {
  pub fn new(label: &'static str, value: impl Into<SharedString>) -> Self {
    Self {
      label,
      value: value.into(),
      open: None,
    }
  }

  /// Shows a dash when there is no value, so the row keeps its place.
  pub fn optional(label: &'static str, value: Option<impl Into<SharedString>>) -> Self {
    let value = value.map(Into::into).filter(|value: &SharedString| !value.is_empty());
    Self::new(label, value.unwrap_or_else(|| "–".into()))
  }

  /// The value leads somewhere.
  #[must_use]
  pub fn opens(mut self, open: impl Fn(&mut App) + 'static) -> Self {
    self.open = Some(Rc::new(open));
    self
  }
}

/// Output or a file that is shown on demand.
#[derive(Clone)]
struct More {
  text: SharedString,
  is_open: bool,
}

/// Something this resource uses, contains or did.
#[derive(Clone)]
pub struct Item {
  icon: Option<AppIcon>,
  tone: Option<Tone>,
  title: SharedString,
  detail: SharedString,
  badges: Vec<(SharedString, Tone)>,
  history: Vec<Tone>,
  open: Option<Open>,
  more: Option<More>,
}

impl Item {
  pub fn new(icon: AppIcon, title: impl Into<SharedString>) -> Self {
    Self {
      icon: Some(icon),
      tone: None,
      title: title.into(),
      detail: SharedString::default(),
      badges: Vec::new(),
      history: Vec::new(),
      open: None,
      more: None,
    }
  }

  /// One whose state matters more than its kind.
  pub fn of_tone(tone: Tone, title: impl Into<SharedString>) -> Self {
    Self {
      icon: None,
      tone: Some(tone),
      ..Self::new(AppIcon::Container, title)
    }
  }

  #[must_use]
  pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
    self.detail = detail.into();
    self
  }

  #[must_use]
  pub fn badge(mut self, label: impl Into<SharedString>, tone: Tone) -> Self {
    self.badges.push((label.into(), tone));
    self
  }

  /// How it went before, oldest first.
  #[must_use]
  pub fn history(mut self, history: impl IntoIterator<Item = Tone>) -> Self {
    self.history = history.into_iter().collect();
    self
  }

  #[must_use]
  pub fn opens(mut self, open: impl Fn(&mut App) + 'static) -> Self {
    self.open = Some(Rc::new(open));
    self
  }

  /// Text to unfold below, from the start if `is_open`.
  #[must_use]
  pub fn more(mut self, text: impl Into<SharedString>, is_open: bool) -> Self {
    let text = text.into();
    self.more = (!text.trim().is_empty()).then_some(More { text, is_open });
    self
  }
}

/// A block of the Info tab.
#[derive(Clone)]
pub enum Section {
  /// Values worth seeing at a glance.
  Tiles(&'static str, Vec<(&'static str, SharedString, Tone)>),
  Facts(Vec<Fact>),
  Items(&'static str, Vec<Item>),
  /// Names and values, such as labels.
  Pairs(&'static str, Vec<(SharedString, SharedString)>),
}

impl Section {
  pub fn counts(title: &'static str, counts: Vec<(&'static str, i64, Tone)>) -> Self {
    let tiles = counts.into_iter();
    Self::Tiles(
      title,
      tiles
        .map(|(label, count, tone)| (label, count.to_string().into(), tone))
        .collect(),
    )
  }

  pub fn labels(labels: &HashMap<String, String>) -> Self {
    Self::pairs("Labels", labels)
  }

  pub fn pairs<'a, K, V>(title: &'static str, pairs: impl IntoIterator<Item = (&'a K, &'a V)>) -> Self
  where
    K: AsRef<str> + ?Sized + 'a,
    V: AsRef<str> + ?Sized + 'a,
  {
    let pairs = pairs.into_iter();
    let mut pairs: Vec<(SharedString, SharedString)> = pairs
      .map(|(name, value)| (name.as_ref().to_string().into(), value.as_ref().to_string().into()))
      .collect();
    pairs.sort();
    Self::Pairs(title, pairs)
  }

  fn is_empty(&self) -> bool {
    match self {
      Self::Tiles(_, tiles) => tiles.is_empty(),
      Self::Facts(facts) => facts.is_empty(),
      Self::Items(_, items) => items.is_empty(),
      Self::Pairs(_, pairs) => pairs.is_empty(),
    }
  }
}

/// What several names begin with, and the rest of this one:
/// `com.docker.compose` and `service`.
fn split_name(name: &str) -> Option<(&str, &str)> {
  if let Some((owner, rest)) = name.split_once('/') {
    return (!owner.is_empty() && !rest.is_empty()).then_some((owner, rest));
  }
  let dots: Vec<usize> = name.match_indices('.').map(|(at, _)| at).collect();
  // Reverse domain names are at least two parts, and most are three.
  let end = *dots.get(2).or_else(|| dots.get(1))?;
  Some((&name[..end], &name[end + 1..]))
}

type Pair = (SharedString, SharedString, SharedString);

/// Pairs by what their names begin with, those that share it with no other
/// first. Each is a short name, the whole name and the value.
fn grouped(pairs: Vec<(SharedString, SharedString)>) -> Vec<(SharedString, Vec<Pair>)> {
  let mut groups: BTreeMap<SharedString, Vec<Pair>> = BTreeMap::new();
  let mut single = Vec::new();
  for (name, value) in pairs {
    match split_name(&name).map(|(owner, rest)| (owner.to_string(), rest.to_string())) {
      Some((owner, rest)) => groups.entry(owner.into()).or_default().push((rest.into(), name, value)),
      None => single.push((name.clone(), name, value)),
    }
  }
  groups.retain(|_, members| {
    if members.len() > 1 {
      return true;
    }
    single.extend(members.drain(..).map(|(_, name, value)| (name.clone(), name, value)));
    false
  });
  single.sort();
  let first = (!single.is_empty()).then(|| (SharedString::default(), single));
  first.into_iter().chain(groups).collect()
}

/// Whether what has this name is better not read over a shoulder.
fn is_secret(name: &str) -> bool {
  let name = name.to_ascii_uppercase();
  let words = [
    "PASSWORD",
    "PASSWD",
    "SECRET",
    "TOKEN",
    "CREDENTIAL",
    "API_KEY",
    "PRIVATE_KEY",
    "ACCESS_KEY",
  ];
  words.iter().any(|word| name.contains(word)) && !name.ends_with("_FILE")
}

/// Digests by their beginning, which is what people compare.
fn shortened(value: &str) -> Option<String> {
  let (kind, digits) = value.split_once(':').unwrap_or(("", value));
  let is_digest = digits.len() >= 40 && digits.bytes().all(|byte| byte.is_ascii_hexdigit());
  is_digest.then(|| {
    let kind = if kind.is_empty() {
      String::new()
    } else {
      format!("{kind}:")
    };
    format!("{kind}{}…", &digits[..12])
  })
}

/// Text in the colors of what it is. JSON is laid out.
pub fn code_block(id: SharedString, text: &str, cx: &App) -> impl IntoElement + use<> {
  let json = serde_json::from_str::<serde_json::Value>(text)
    .ok()
    .filter(|json| json.is_object() || json.is_array())
    .and_then(|json| serde_json::to_string_pretty(&json).ok());
  let language = if json.is_some() { "json" } else { "text" };
  let text = json.unwrap_or_else(|| text.to_string());
  fenced(id, language, &text, cx)
}

/// A command to copy into a terminal.
pub fn command_block(id: SharedString, command: &str, cx: &App) -> impl IntoElement + use<> {
  fenced(id, "bash", command, cx)
}

fn fenced(id: SharedString, language: &str, text: &str, cx: &App) -> impl IntoElement + use<> {
  // A fence longer than any in the text.
  let ticks = text.split(|c| c != '`').map(str::len).max().unwrap_or(0).max(2) + 1;
  let fence = "`".repeat(ticks);
  let block = TextView::markdown(id, format!("{fence}{language}\n{text}\n{fence}")).selectable(true);
  div().w_full().text_color(cx.theme().foreground).child(block)
}

/// Rows in one frame, with lines between them.
fn card(rows: impl IntoIterator<Item = Stateful<Div>>, cx: &App) -> Div {
  let theme = cx.theme();
  let border = theme.border;
  let rows = rows.into_iter().enumerate();
  v_flex()
    .border_1()
    .border_color(border)
    .rounded(theme.radius)
    .overflow_hidden()
    .children(rows.map(|(ix, row)| row.when(ix > 0, |row| row.border_t_1().border_color(border))))
}

/// A button that copies `value`, shown while its row is pointed at.
fn copy(id: &str, what: &str, value: SharedString) -> Div {
  div()
    .flex_shrink_0()
    .invisible()
    .group_hover("info-row", Styled::visible)
    .child(
      Clipboard::new(SharedString::from(format!("copy-{id}")))
        .accessibility_label(format!("Copy {what}"))
        .value(value),
    )
}

fn row(id: &str) -> Stateful<Div> {
  h_flex()
    .id(SharedString::from(id.to_string()))
    .group("info-row")
    .w_full()
    .gap_3()
    .px_3()
    .py_2()
    .text_sm()
}

/// Makes a row a button that leads somewhere.
fn leading(row: Stateful<Div>, name: &SharedString, open: Open, cx: &App) -> Stateful<Div> {
  let (hover, focus) = (cx.theme().list_hover, cx.theme().list_active);
  row
    .tab_index(0)
    .focus_visible(move |el| el.bg(focus))
    .role(Role::Button)
    .aria_label(name.clone())
    .cursor_pointer()
    .hover(move |el| el.bg(hover))
    .on_click(move |_, _, cx| open(cx))
}

fn badge(label: SharedString, tone: Tone, cx: &App) -> Div {
  let color = tone.color(cx);
  div()
    .flex_shrink_0()
    .px_1p5()
    .rounded_sm()
    .text_xs()
    .bg(color.opacity(0.12))
    .text_color(color)
    .child(label)
}

fn render_tiles(tiles: Vec<(&'static str, SharedString, Tone)>, cx: &App) -> Div {
  let theme = cx.theme();
  let tiles = tiles.into_iter().map(|(label, value, tone)| {
    v_flex()
      .flex_1()
      .min_w(rems(6.5))
      .px_3()
      .py_2()
      .border_1()
      .border_color(theme.border)
      .rounded(theme.radius)
      .child(div().text_xs().text_color(theme.muted_foreground).child(label))
      .child(
        div()
          .text_lg()
          .font_weight(FontWeight::SEMIBOLD)
          .whitespace_nowrap()
          .when(tone != Tone::Neutral, |el| el.text_color(tone.color(cx)))
          .child(value),
      )
  });
  h_flex().flex_wrap().items_stretch().gap_2().children(tiles)
}

fn render_facts(id: &str, facts: Vec<Fact>, cx: &App) -> Div {
  let theme = cx.theme();
  let rows = facts.into_iter().map(|fact| {
    let id = format!("{id}-{}", fact.label);
    let is_link = fact.open.is_some();
    let is_missing = fact.value == "–";
    let line = row(&id)
      .items_start()
      .child(
        div()
          .w(rems(8.))
          .flex_shrink_0()
          .text_color(theme.muted_foreground)
          .child(fact.label),
      )
      .child(
        div()
          .flex_1()
          .min_w_0()
          .whitespace_normal()
          .when(is_link, |el| el.text_color(theme.link))
          .when(is_missing, |el| el.text_color(theme.muted_foreground))
          .child(fact.value.clone()),
      )
      .when(!is_missing, |el| {
        el.child(copy(&id, &fact.label.to_lowercase(), fact.value.clone()))
      });
    match fact.open {
      Some(open) => leading(line, &fact.value, open, cx),
      None => line,
    }
  });
  card(rows, cx)
}

/// Whether what `key` stands for is unfolded, and what to do to change that.
fn unfolded(key: String, from_start: bool, window: &mut Window, cx: &mut App) -> (bool, Open) {
  let state = window.use_keyed_state(SharedString::from(key), cx, move |_, _| from_start);
  let is_open = *state.read(cx);
  let toggle = Rc::new(move |cx: &mut App| {
    state.update(cx, |is_open, cx| {
      *is_open = !*is_open;
      cx.notify();
    });
  });
  (is_open, toggle)
}

fn render_item(id: &str, item: Item, window: &mut Window, cx: &mut App) -> Stateful<Div> {
  let more = item.more.map(|more| {
    let (is_open, toggle) = unfolded(format!("{id}-more"), more.is_open, window, cx);
    (more.text, is_open, toggle)
  });
  let theme = cx.theme();
  let is_related = item.open.is_some();
  let mark = match (item.icon, item.tone) {
    (_, Some(tone)) => status_dot(tone, cx).into_any_element(),
    (Some(icon), None) => Icon::new(icon)
      .small()
      .text_color(theme.muted_foreground)
      .into_any_element(),
    (None, None) => div().into_any_element(),
  };
  let text = v_flex()
    .flex_1()
    .min_w_0()
    .child(div().whitespace_normal().child(item.title.clone()))
    .when(!item.detail.is_empty(), |el| {
      el.child(
        div()
          .text_xs()
          .text_color(theme.muted_foreground)
          .whitespace_normal()
          .child(item.detail.clone()),
      )
    });
  let chevron = match &more {
    Some((_, true, _)) => Some(IconName::ChevronDown),
    Some((_, false, _)) => Some(IconName::ChevronRight),
    None => is_related.then_some(IconName::ChevronRight),
  };
  let line = row(id)
    .child(mark)
    .child(text)
    .when(!item.history.is_empty(), |el| {
      let bar = |tone: Tone| div().w_1().h_4().rounded_sm().bg(tone.color(cx));
      el.child(h_flex().gap_1().children(item.history.iter().map(|tone| bar(*tone))))
    })
    .children(item.badges.into_iter().map(|(label, tone)| badge(label, tone, cx)))
    .when(more.is_none(), |el| el.child(copy(id, &item.title, item.title.clone())))
    .children(chevron.map(|icon| Icon::new(icon).small().text_color(theme.muted_foreground)));
  match (more, item.open) {
    (Some((text, is_open, toggle)), _) => {
      let line = leading(line, &item.title, toggle, cx);
      let id = SharedString::from(format!("{id}-text"));
      v_flex()
        .id(SharedString::from(format!("{id}-block")))
        .child(line)
        .when(is_open, |el| {
          el.child(div().px_3().pb_2().child(code_block(id, &text, cx)))
        })
    }
    (None, Some(open)) => leading(line, &item.title, open, cx),
    (None, None) => line,
  }
}

fn render_value(id: &str, name: &str, value: &SharedString, window: &mut Window, cx: &mut App) -> Div {
  let (is_shown, toggle) = unfolded(format!("{id}-shown"), !is_secret(name), window, cx);
  let theme = cx.theme();
  let shown = div().flex_1().min_w_0().whitespace_normal();
  let shown = if value.is_empty() {
    shown.text_color(theme.muted_foreground).child("empty")
  } else if is_shown {
    shown.child(shortened(value).map_or_else(|| value.clone(), Into::into))
  } else {
    shown.text_color(theme.muted_foreground).child("••••••••")
  };
  h_flex()
    .flex_1()
    .min_w_0()
    .gap_1()
    .child(shown)
    .when(is_secret(name) && !value.is_empty(), |el| {
      let (icon, label) = if is_shown {
        (IconName::EyeOff, "Hide")
      } else {
        (IconName::Eye, "Show")
      };
      el.child(
        Button::new(SharedString::from(format!("{id}-show")))
          .icon(icon)
          .ghost()
          .xsmall()
          .tooltip(label)
          .on_click(move |_, _, cx| toggle(cx)),
      )
    })
}

fn render_pairs(id: &str, pairs: Vec<Pair>, window: &mut Window, cx: &mut App) -> Div {
  let mono = cx.theme().mono_font_family.clone();
  let rows: Vec<_> = pairs
    .into_iter()
    .map(|(short, name, value)| {
      let id = format!("{id}-{name}");
      let shown = render_value(&id, &name, &value, window, cx);
      let muted = cx.theme().muted_foreground;
      row(&id)
        .items_start()
        .py_1p5()
        .text_xs()
        .font_family(mono.clone())
        .child(
          div()
            .w(gpui_kit::relative(0.36))
            .flex_shrink_0()
            .whitespace_normal()
            .text_color(muted)
            .child(short),
        )
        .child(shown)
        .child(copy(&id, &name, value))
    })
    .collect();
  card(rows, cx)
}

/// Those of `rows` that show before the rest are asked for, and the button
/// that asks.
fn limited<T>(id: &str, mut rows: Vec<T>, window: &mut Window, cx: &mut App) -> (Vec<T>, Option<Div>) {
  let count = rows.len();
  // A button that would reveal one row takes the room of that row.
  if count <= ROWS_SHOWN + 1 {
    return (rows, None);
  }
  let (is_open, toggle) = unfolded(format!("{id}-all"), false, window, cx);
  if !is_open {
    rows.truncate(ROWS_SHOWN);
  }
  let label = if is_open {
    "Show fewer".to_string()
  } else {
    format!("Show all {count}")
  };
  let button = Button::new(SharedString::from(format!("{id}-toggle")))
    .label(label)
    .link()
    .small()
    .on_click(move |_, _, cx| toggle(cx));
  (rows, Some(h_flex().child(button)))
}

fn render_section(owner: &str, section: Section, window: &mut Window, cx: &mut App) -> Div {
  let block = v_flex().gap_2();
  let titled = |title: &'static str| block.when(!title.is_empty(), |el| el.child(section_title(title)));
  match section {
    Section::Tiles(title, tiles) => titled(title).child(render_tiles(tiles, cx)),
    Section::Facts(facts) => {
      let first = facts.first().map(|fact| fact.label).unwrap_or_default();
      titled("").child(render_facts(&format!("{owner}-{first}"), facts, cx))
    }
    Section::Items(title, items) => {
      let id = format!("{owner}-{title}");
      let (items, button) = limited(&id, items, window, cx);
      let rows: Vec<_> = items
        .into_iter()
        .enumerate()
        .map(|(ix, item)| render_item(&format!("{id}-{ix}"), item, window, cx))
        .collect();
      titled(title).child(card(rows, cx)).children(button)
    }
    Section::Pairs(title, pairs) => {
      let mut block = titled(title);
      for (group, pairs) in grouped(pairs) {
        let id = format!("{owner}-{title}-{group}");
        let (pairs, button) = limited(&id, pairs, window, cx);
        let muted = cx.theme().muted_foreground;
        let rows = render_pairs(&id, pairs, window, cx);
        block = block
          .when(!group.is_empty(), |el| {
            el.child(div().pt_1().text_xs().text_color(muted).child(group))
          })
          .child(rows)
          .children(button);
      }
      block
    }
  }
}

pub(super) fn render_sections(
  owner: &str,
  mut sections: Vec<Section>,
  window: &mut Window,
  cx: &mut App,
) -> impl IntoElement + use<> {
  sections.sort_by_key(|section| !matches!(section, Section::Tiles(..)));
  let sections: Vec<_> = sections
    .into_iter()
    .filter(|section| !section.is_empty())
    .map(|section| render_section(owner, section, window, cx))
    .collect();
  pane_scroll("info", v_flex().gap_6().children(sections))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn labels_of_one_tool_are_listed_together() {
    let pairs = [
      "com.docker.compose.project",
      "com.docker.compose.project.config_files",
      "maintainer",
      "app.kubernetes.io/name",
      "org.opencontainers.image.title",
      "app.kubernetes.io/part-of",
    ];
    let pairs = pairs.map(|name| (name.into(), "x".into())).to_vec();
    let groups: Vec<(String, Vec<String>)> = grouped(pairs)
      .into_iter()
      .map(|(group, pairs)| {
        let names = pairs.iter().map(|(short, ..)| short.to_string()).collect();
        (group.to_string(), names)
      })
      .collect();
    let expected = [
      ("", vec!["maintainer", "org.opencontainers.image.title"]),
      ("app.kubernetes.io", vec!["name", "part-of"]),
      ("com.docker.compose", vec!["project", "project.config_files"]),
    ];
    let expected = expected.map(|(group, names)| (group.to_string(), names.iter().map(ToString::to_string).collect()));
    assert_eq!(groups, expected);
  }

  #[test]
  fn only_secrets_are_hidden() {
    for name in ["POSTGRES_PASSWORD", "api_token", "AWS_SECRET_ACCESS_KEY"] {
      assert!(is_secret(name), "{name}");
    }
    for name in ["POSTGRES_PASSWORD_FILE", "PATH", "KEYBOARD"] {
      assert!(!is_secret(name), "{name}");
    }
  }

  #[test]
  fn only_digests_are_shortened() {
    let digest = "a8fb18930226142341addf4d27fec1a9960d21391d1240e3ece1a2b694624ec8";
    assert_eq!(shortened(digest).as_deref(), Some("a8fb18930226…"));
    assert_eq!(
      shortened(&format!("sha256:{digest}")).as_deref(),
      Some("sha256:a8fb18930226…")
    );
    assert_eq!(shortened("http://example.com"), None);
    assert_eq!(shortened("5.8.1"), None);
  }
}
