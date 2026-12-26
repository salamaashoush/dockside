//! One field to go anywhere, find any resource and run any command.

use std::rc::Rc;

use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme, Icon, IconName, IndexPath, Sizable, WindowExt, h_flex};
use gpui_kit::{Action, App, Context, Entity, Render, SharedString, Window, div, prelude::*, px, rems};

use super::catalog;
use super::pages;
use super::resource;
use crate::app::MainFocus;
use crate::assets::AppIcon;
use crate::keybindings::{CONTEXT, Refresh, ShowKeyboardShortcuts};
use crate::services;

const SHOWN: usize = 50;

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
struct Entry {
  icon: Icon,
  label: SharedString,
  /// Tells apart those with the same label.
  detail: Option<SharedString>,
  kind: SharedString,
  /// Its key is shown.
  action: Option<Rc<dyn Action>>,
  run: Run,
}

impl Entry {
  fn new(
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    kind: impl Into<SharedString>,
    run: impl Fn(&mut Window, &mut App) + 'static,
  ) -> Self {
    Self {
      icon: icon.into(),
      label: label.into(),
      detail: None,
      kind: kind.into(),
      action: None,
      run: Rc::new(run),
    }
  }

  fn of(action: &resource::Action, kind: impl Into<SharedString>) -> Self {
    let run = action.clone();
    Self::new(action.icon.clone(), action.label.clone(), kind, move |window, cx| {
      run.run(window, cx);
    })
  }

  /// `shows_kind` where different kinds are mixed.
  fn item(&self, shows_kind: bool) -> CommandItem {
    let entry = self.clone();
    CommandItem::new().label(self.label.clone()).child(move |window, cx| {
      let muted = cx.theme().muted_foreground;
      let key = entry
        .action
        .as_ref()
        .and_then(|action| Kbd::binding_for_action(action.as_ref(), Some(CONTEXT), window));
      h_flex()
        .w_full()
        .gap_3()
        .text_sm()
        .child(entry.icon.clone().small().text_color(muted))
        .child(div().truncate().child(entry.label.clone()))
        .child(
          div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(muted)
            .children(entry.detail.clone()),
        )
        .when(shows_kind, |el| {
          el.child(div().flex_shrink_0().text_color(muted).child(entry.kind.clone()))
        })
        .children(key)
    })
  }
}

/// How badly `word` matches `text`, both in lower case. Nothing when it
/// doesn't.
fn distance(word: &str, text: &str) -> Option<usize> {
  if let Some(at) = text.find(word) {
    let starts_word = at == 0 || !text[..at].ends_with(char::is_alphanumeric);
    return Some(match (at, starts_word) {
      (0, _) if text.len() == word.len() => 0,
      (0, _) => 1,
      (_, true) => 2,
      _ => 3,
    });
  }
  // The letters in order, for names nobody types in full.
  let starts_alike = text
    .split(|letter: char| !letter.is_alphanumeric())
    .any(|part| part.chars().next() == word.chars().next());
  let mut letters = text.chars();
  let is_abbreviation =
    word.len() > 3 && starts_alike && word.chars().all(|letter| letters.any(|other| other == letter));
  is_abbreviation.then_some(6)
}

/// The distance of a whole query, where every word has to match something.
fn rank(query: &str, entry: &Entry) -> Option<usize> {
  let label = entry.label.to_lowercase();
  let others = [Some(&entry.kind), entry.detail.as_ref()];
  let others: Vec<String> = others.into_iter().flatten().map(|text| text.to_lowercase()).collect();
  query.split_whitespace().try_fold(0, |total, word| {
    let elsewhere = others.iter().filter_map(|text| distance(word, text)).min();
    let best = distance(word, &label).or(elsewhere.map(|distance| distance + 3))?;
    Some(total + best)
  })
}

fn search(query: &str, entries: impl Iterator<Item = Entry>) -> Vec<Entry> {
  let query = query.to_lowercase();
  let mut found: Vec<(usize, Entry)> = entries
    .filter_map(|entry| rank(&query, &entry).map(|rank| (rank, entry)))
    .collect();
  found.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.label.len().cmp(&y.label.len())));
  found.into_iter().take(SHOWN).map(|(_, entry)| entry).collect()
}

struct Section {
  title: Option<SharedString>,
  entries: Vec<Entry>,
}

pub struct Finder {
  state: Entity<CommandState>,
  /// Offered before anything is typed.
  suggested: Vec<Section>,
  /// Only found by typing.
  others: Vec<Entry>,
  shown: Vec<Section>,
}

fn pages(cx: &App) -> Vec<Entry> {
  let pages = pages::available(cx).into_iter();
  pages
    .map(|page| {
      let view = page.view;
      let mut entry = Entry::new(page.icon, page.name, "Page", move |_, cx| services::set_view(view, cx));
      entry.action = page.action.map(Rc::from);
      entry
    })
    .collect()
}

fn commands(cx: &App) -> Vec<Entry> {
  let mut commands = Vec::new();
  for kind in catalog::kinds(cx) {
    if let Some(create) = kind.create {
      let open = create.open;
      commands.push(Entry::new(AppIcon::Plus, create.label, "Command", move |window, cx| {
        open(window, cx);
      }));
    }
    for action in (kind.commands)() {
      let mut entry = Entry::of(&action, "Command");
      let mut noun = kind.noun.many.to_string();
      noun[..1].make_ascii_uppercase();
      entry.detail = Some(noun.into());
      commands.push(entry);
    }
  }
  let mut refresh = Entry::new(AppIcon::Refresh, "Refresh everything", "Command", |_, cx| {
    services::load_initial_data(cx);
  });
  refresh.action = Some(Rc::new(Refresh));
  let mut shortcuts = Entry::new(IconName::Info, "Keyboard shortcuts", "Command", super::shortcuts::open);
  shortcuts.action = Some(Rc::new(ShowKeyboardShortcuts));
  let setup = Entry::new(
    IconName::CircleCheck,
    "Check setup…",
    "Command",
    super::setup_dialog::open,
  );
  let about = Entry::new(IconName::Info, "About Dockside", "Command", super::about::open_about);
  commands.extend([refresh, shortcuts, setup, about]);
  commands
}

fn settings() -> impl Iterator<Item = Entry> {
  super::settings::index().into_iter().map(|(label, tab, open)| {
    let mut entry = Entry::new(AppIcon::Settings, label, "Setting", move |_, cx| open(cx));
    entry.detail = Some(tab.into());
    entry
  })
}

fn resources(cx: &App) -> Vec<Entry> {
  let mut found: Vec<Entry> = settings().collect();
  for kind in catalog::kinds(cx).into_iter().map(Rc::new) {
    for row in (kind.rows)(cx) {
      let (opened, id) = (Rc::clone(&kind), row.id);
      let mut entry = Entry::new(kind.icon, row.title, kind.noun.one, move |_, cx| opened.open(&id, cx));
      entry.detail = row.status;
      found.push(entry);
    }
  }
  found
}

impl Finder {
  fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let mut suggested = Vec::new();
    if let Some(selected) = catalog::selection(cx) {
      let actions = selected.actions.iter();
      suggested.push(Section {
        title: Some(selected.title.clone()),
        entries: actions
          .map(|action| Entry::of(action, selected.title.clone()))
          .collect(),
      });
    }
    suggested.push(Section {
      title: Some("Go to".into()),
      entries: pages(cx),
    });
    suggested.push(Section {
      title: Some("Commands".into()),
      entries: commands(cx),
    });
    let mut finder = Self {
      state: cx.new(|cx| CommandState::new(window, cx)),
      suggested,
      others: resources(cx),
      shown: Vec::new(),
    };
    finder.find("");
    finder
  }

  fn find(&mut self, query: &str) {
    self.shown = if query.trim().is_empty() {
      let sections = self.suggested.iter();
      sections
        .map(|section| Section {
          title: section.title.clone(),
          entries: section.entries.clone(),
        })
        .collect()
    } else {
      let suggested = self.suggested.iter().flat_map(|section| &section.entries);
      vec![Section {
        title: None,
        entries: search(query, suggested.chain(&self.others).cloned()),
      }]
    };
  }

  fn run_at(&self, at: IndexPath) -> Option<Run> {
    let entry = self.shown.get(at.section)?.entries.get(at.row)?;
    Some(Rc::clone(&entry.run))
  }
}

impl Render for Finder {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let (typed, chosen) = (cx.entity().downgrade(), cx.entity().downgrade());
    let groups = self.shown.iter().map(|section| {
      let group = CommandGroup::new().items(section.entries.iter().map(|entry| entry.item(section.title.is_none())));
      match &section.title {
        Some(title) => group.label(title.clone()),
        None => group,
      }
    });
    groups
      .fold(Command::new(&self.state), Command::group)
      .filterable(false)
      .bordered(false)
      .large()
      .max_h(rems(26.))
      .placeholder("Find a resource, page or command")
      .empty(|_, _, cx| {
        div()
          .p_6()
          .text_sm()
          .text_center()
          .text_color(cx.theme().muted_foreground)
          .child("Nothing matches.")
      })
      .on_query(move |query, _, cx| {
        let query = query.to_string();
        let _ = typed.update(cx, |this, cx| {
          this.find(&query);
          cx.notify();
        });
      })
      .on_confirm(move |at, window, cx| {
        let run = chosen.read_with(cx, |this, _| this.run_at(at)).ok().flatten();
        if let Some(run) = run {
          window.close_dialog(cx);
          // Not to what had it before, which may be on another page now.
          cx.global::<MainFocus>().0.clone().focus(window, cx);
          run(window, cx);
        }
      })
  }
}

pub fn open(window: &mut Window, cx: &mut App) {
  if window.has_active_dialog(cx) {
    return;
  }
  catalog::load_all(cx);
  let finder = cx.new(|cx| Finder::new(window, cx));
  let state = finder.read(cx).state.clone();
  window.open_dialog(cx, move |dialog, _, _| {
    dialog
      .w(px(640.))
      .p_0()
      .close_button(false)
      .on_ok(|_, _, _| false)
      .child(finder.clone())
  });
  // The dialog takes the focus when it opens.
  window.defer(cx, move |window, cx| {
    state.update(cx, |state, cx| state.focus(window, cx));
  });
}

#[cfg(test)]
mod tests {
  use super::*;

  fn entry(label: &'static str, kind: &'static str) -> Entry {
    Entry::new(AppIcon::Pod, label, kind, |_, _| {})
  }

  fn found(query: &str, entries: &[Entry]) -> Vec<String> {
    let found = search(query, entries.iter().cloned());
    found.into_iter().map(|entry| entry.label.to_string()).collect()
  }

  #[test]
  fn the_closest_name_comes_first() {
    let entries = [
      entry("my-web", "container"),
      entry("cobweb", "container"),
      entry("web-cache", "container"),
      entry("web", "container"),
    ];
    assert_eq!(found("web", &entries), ["web", "web-cache", "my-web", "cobweb"]);
    assert_eq!(found("WEB", &entries).len(), 4);
  }

  #[test]
  fn every_word_has_to_match_but_the_kind_counts() {
    let entries = [entry("web", "container"), entry("web", "pod"), entry("db", "pod")];
    let pods = search("web pod", entries.iter().cloned());
    assert_eq!(pods.len(), 1);
    assert_eq!(pods[0].kind, "pod");
    assert_eq!(found("nothing", &entries), Vec::<String>::new());
  }

  #[test]
  fn abbreviations_find_long_names() {
    let entries = [entry("Stateful sets", "Page"), entry("Secrets", "Page")];
    assert_eq!(found("stsets", &entries), ["Stateful sets"]);
    let entries = [entry("Show or hide Kubernetes", "Command")];
    assert_eq!(found("web", &entries), Vec::<String>::new());
  }
}
