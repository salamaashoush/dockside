//! Every setting on one screen. [`fields`] describes them; this draws them
//! and saves what is valid.

mod dns;
mod fields;
mod keys;
mod transfer;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use dockside_core::colima::ColimaClient;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab as TabItem, TabBar};
use gpui_kit::component::{ActiveTheme, Icon, IndexPath, Sizable, WindowExt, button::Button, h_flex, v_flex};
use gpui_kit::{
  AnyElement, App, Context, Div, Entity, Global, Render, SharedString, Subscription, Task, Window, div, prelude::*,
  rems,
};

use self::fields::{Control, Setting, Tab, sections};
use super::components::render_page_header;
use super::resource::section_title;
use super::shell::DialogShell;
use crate::assets::AppIcon;
use crate::services;
use crate::state::{AppSettings, CurrentView, StateChanged, docker_state, settings_state};

/// Offered as buttons side by side up to here, as a menu beyond.
const FEW: usize = 4;
/// A pause in typing this long means the value is finished.
const SETTLED: Duration = Duration::from_millis(800);

type Menu = SelectState<SearchableVec<SharedString>>;

type Open = Rc<dyn Fn(&mut App)>;

/// The tab that is open, or opens next.
struct OpenTab(Tab);

impl Global for OpenTab {}

fn open_tab(cx: &App) -> Tab {
  cx.try_global::<OpenTab>().map_or(Tab::General, |open| open.0)
}

/// Every setting by name, with what opens it.
pub fn index() -> Vec<(&'static str, &'static str, Open)> {
  let mut index: Vec<(_, _, Open)> = Vec::new();
  for tab in Tab::ALL {
    let open = Rc::new(move |cx: &mut App| {
      cx.set_global(OpenTab(tab));
      services::set_view(CurrentView::Settings, cx);
    });
    for setting in sections(tab).into_iter().flat_map(|(_, settings)| settings) {
      index.push((setting.label, tab.label(), open.clone()));
    }
  }
  index
}

pub struct SettingsView {
  /// Shows only the settings that match, from every tab.
  filter: Entity<InputState>,
  /// The shortcut whose new key is awaited.
  recording: Option<(&'static str, Subscription)>,
  inputs: HashMap<&'static str, Entity<InputState>>,
  menus: HashMap<&'static str, Entity<Menu>>,
  /// What is wrong with what was typed, which therefore isn't saved.
  errors: HashMap<&'static str, String>,
  /// Values about to be saved.
  pending: HashMap<&'static str, Task<()>>,
  downloads: SharedString,
  controls: Vec<Subscription>,
  _subscriptions: [Subscription; 2],
}

fn all() -> impl Iterator<Item = Setting> {
  let sections = Tab::ALL.into_iter().flat_map(sections);
  sections.flat_map(|(_, settings)| settings)
}

fn find(label: &str) -> Option<Setting> {
  all().find(|setting| setting.label == label)
}

impl SettingsView {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let on_state = cx.subscribe(&docker_state(cx), |_, _, event, cx| {
      let is_shown = matches!(
        event,
        StateChanged::ContainersUpdated | StateChanged::ContainerDetailsUpdated
      );
      if open_tab(cx) == Tab::LocalDns && is_shown {
        cx.notify();
      }
    });
    let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find a setting"));
    let on_filter = cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify());
    let mut view = Self {
      filter,
      recording: None,
      inputs: HashMap::new(),
      menus: HashMap::new(),
      errors: HashMap::new(),
      pending: HashMap::new(),
      downloads: SharedString::default(),
      controls: Vec::new(),
      _subscriptions: [on_state, on_filter],
    };
    view.fill_in(window, cx);
    view
  }

  /// Make the controls show what is saved.
  fn fill_in(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.errors.clear();
    self.pending.clear();
    self.controls.clear();
    let settings = settings_state(cx).read(cx).settings.clone();
    for Setting { label, control, .. } in all() {
      match control {
        Control::Switch(..) => {}
        Control::Text { placeholder, get, .. } => {
          let value = get(&settings);
          let input = cx.new(|cx| {
            InputState::new(window, cx)
              .placeholder(placeholder())
              .default_value(value)
          });
          self
            .controls
            .push(cx.subscribe(&input, move |this, _, event, cx| match event {
              InputEvent::Change => this.on_typed(label, cx),
              InputEvent::PressEnter { .. } | InputEvent::Blur => this.save(label, cx),
              InputEvent::Focus => {}
            }));
          self.inputs.insert(label, input);
        }
        Control::Choice { options, get, .. } => {
          let options = options();
          if options.len() <= FEW {
            continue;
          }
          let selected = Some(IndexPath::new(get(&settings)));
          let menu = cx.new(|cx| SelectState::new(SearchableVec::new(options), selected, window, cx).searchable(true));
          let on_pick =
            move |_: &mut Self, _, event: &SelectEvent<SearchableVec<SharedString>>, cx: &mut Context<'_, Self>| {
              let SelectEvent::Confirm(Some(picked)) = event else {
                return;
              };
              Self::pick(label, picked, cx);
            };
          self.controls.push(cx.subscribe(&menu, on_pick));
          self.menus.insert(label, menu);
        }
      }
    }
  }

  fn on_typed(&mut self, label: &'static str, cx: &mut Context<'_, Self>) {
    let saving = cx.spawn(async move |this, cx| {
      cx.background_executor().timer(SETTLED).await;
      let _ = this.update(cx, |this, cx| this.save(label, cx));
    });
    self.pending.insert(label, saving);
  }

  /// Save what was typed, unless something is wrong with it.
  fn save(&mut self, label: &'static str, cx: &mut Context<'_, Self>) {
    if self.pending.remove(label).is_none() {
      return;
    }
    let (Some(setting), Some(input)) = (find(label), self.inputs.get(label)) else {
      return;
    };
    let Control::Text { set, .. } = setting.control else {
      return;
    };
    let text = input.read(cx).value();
    let mut changed = settings_state(cx).read(cx).settings.clone();
    match set(&mut changed, &text) {
      Ok(()) => {
        self.errors.remove(label);
        services::change_settings(cx, |settings| {
          // Checked above.
          let _ = set(settings, &text);
        });
        if let Some(apply) = setting.apply {
          apply(cx);
        }
      }
      Err(why) => {
        self.errors.insert(label, why);
      }
    }
    cx.notify();
  }

  fn pick(label: &'static str, picked: &SharedString, cx: &mut Context<'_, Self>) {
    let Some(setting) = find(label) else {
      return;
    };
    let Control::Choice { options, set, .. } = setting.control else {
      return;
    };
    if let Some(ix) = options().iter().position(|option| option == picked) {
      services::change_settings(cx, |settings| set(settings, ix));
      if let Some(apply) = setting.apply {
        apply(cx);
      }
    }
    cx.notify();
  }

  /// Take on `settings` whole.
  fn replace(&mut self, settings: AppSettings, window: &mut Window, cx: &mut Context<'_, Self>) {
    services::replace_settings(settings, cx);
    self.fill_in(window, cx);
    cx.notify();
  }

  fn measure_downloads(cx: &mut Context<'_, Self>) {
    let size = cx.background_executor().spawn(async { ColimaClient::cache_size() });
    cx.spawn(async move |this, cx| {
      let size = size.await.unwrap_or_else(|_| "Unknown size".into());
      let _ = this.update(cx, |this, cx| {
        this.downloads = size.into();
        cx.notify();
      });
    })
    .detach();
  }

  fn render_control(&self, setting: &Setting, is_locked: bool, cx: &Context<'_, Self>) -> AnyElement {
    let label = setting.label;
    let settings = &settings_state(cx).read(cx).settings;
    let apply = setting.apply;
    match setting.control {
      Control::Switch(get, set) => Switch::new(label)
        .accessibility_label(label)
        .checked(get(settings))
        .on_click(cx.listener(move |_, on: &bool, _, cx| {
          services::change_settings(cx, |settings| set(settings, *on));
          if let Some(apply) = apply {
            apply(cx);
          }
          cx.notify();
        }))
        .into_any_element(),
      Control::Text { .. } => {
        let input = self.inputs.get(label);
        div()
          .w(rems(18.))
          .children(input.map(|input| Input::new(input).aria_label(label).small().disabled(is_locked)))
          .into_any_element()
      }
      Control::Choice { options, get, .. } => {
        if let Some(menu) = self.menus.get(label) {
          let menu = Select::new(menu).accessibility_label(label).small();
          return div().w(rems(18.)).child(menu).into_any_element();
        }
        let options = options();
        let choices = options.clone();
        TabBar::new(label)
          .segmented()
          .small()
          .selected_index(get(settings))
          .children(options.into_iter().map(|option| TabItem::new().label(option)))
          .on_click(cx.listener(move |_, ix: &usize, _, cx| {
            if let Some(picked) = choices.get(*ix) {
              Self::pick(label, picked, cx);
            }
          }))
          .into_any_element()
      }
    }
  }

  fn render_section(&self, title: &'static str, settings: &[Setting], cx: &Context<'_, Self>) -> Div {
    // Moving it while it runs would leave the system pointing at the old place.
    let is_locked = title == dns::PORTS && settings_state(cx).read(cx).settings.dns_enabled;
    let rows = settings.iter().map(|setting| {
      let control = self.render_control(setting, is_locked, cx);
      row(setting.label, setting.hint, control, cx).when_some(self.errors.get(setting.label), |el, why| {
        el.child(div().text_sm().text_color(cx.theme().danger).child(why.clone()))
      })
    });
    section(title, rows.collect(), cx)
  }

  fn render_colima_extras(&self, cx: &Context<'_, Self>) -> Div {
    let edit = Button::new("edit-template")
      .label("Edit…")
      .outline()
      .small()
      .on_click(|_, window, cx| edit_template(window, cx));
    let delete = Button::new("delete-downloads")
      .label("Delete")
      .outline()
      .small()
      .on_click(cx.listener(|this, _, _, cx| {
        services::prune_cache(cx);
        this.downloads = "Deleting…".into();
        let later = cx.spawn(async move |this, cx| {
          cx.background_executor().timer(Duration::from_secs(3)).await;
          let _ = this.update(cx, |_, cx| Self::measure_downloads(cx));
        });
        later.detach();
      }));
    let size = div()
      .text_sm()
      .text_color(cx.theme().muted_foreground)
      .child(self.downloads.clone());
    let rows = vec![
      row(
        "Template",
        "The configuration file new machines start from.",
        edit.into_any_element(),
        cx,
      ),
      row(
        "Unused downloads",
        "Disk images Colima keeps for the next machine.",
        h_flex().gap_3().child(size).child(delete).into_any_element(),
        cx,
      ),
    ];
    section("Files", rows, cx)
  }
}

/// One line: what it is on the left, what to do about it on the right.
fn row(label: &'static str, hint: &'static str, control: AnyElement, cx: &App) -> Div {
  v_flex().px_3().py_2p5().gap_1().child(
    h_flex()
      .gap_6()
      .justify_between()
      .child(
        v_flex()
          .flex_1()
          .min_w_0()
          .child(div().text_sm().child(label))
          .when(!hint.is_empty(), |el| {
            el.child(div().text_xs().text_color(cx.theme().muted_foreground).child(hint))
          }),
      )
      .child(div().flex_shrink_0().child(control)),
  )
}

fn section(title: &'static str, rows: Vec<Div>, cx: &App) -> Div {
  let border = cx.theme().border;
  v_flex().gap_2().child(section_title(title)).child(
    v_flex()
      .border_1()
      .border_color(border)
      .rounded(cx.theme().radius)
      .children(
        rows
          .into_iter()
          .enumerate()
          .map(|(ix, row)| row.when(ix > 0, |row| row.border_t_1().border_color(border))),
      ),
  )
}

fn edit_template(window: &mut Window, cx: &mut App) {
  let template = match ColimaClient::read_template() {
    Ok(template) => template,
    Err(err) => {
      services::report_failure(format!("Couldn't read the template: {err:#}"), cx);
      return;
    }
  };
  let editor = cx.new(|cx| EditorState::new(window, cx).language("yaml").default_value(template));
  let edited = editor.clone();
  let content = cx.new(|_| TemplateEditor { editor });
  DialogShell::new("Template for new machines")
    .width(720.)
    .confirm("Save", move |window, cx| {
      let template = edited.read(cx).value();
      match ColimaClient::write_template(&template) {
        Ok(()) => window.close_dialog(cx),
        Err(err) => services::report_failure(format!("Couldn't save the template: {err:#}"), cx),
      }
    })
    .show(content, window, cx);
}

struct TemplateEditor {
  editor: Entity<EditorState>,
}

impl Render for TemplateEditor {
  fn render(&mut self, _window: &mut Window, _cx: &mut Context<'_, Self>) -> impl IntoElement {
    div().h(rems(28.)).child(Editor::new(&self.editor).size_full())
  }
}

impl SettingsView {
  fn render_tab(&self, tab: Tab, cx: &mut Context<'_, Self>) -> Div {
    let sections = sections(tab);
    let sections = sections
      .iter()
      .map(|(title, settings)| self.render_section(title, settings, cx));
    let sections: Vec<Div> = sections.collect();
    let content = v_flex().gap_6();
    match tab {
      Tab::General => content.children(sections).child(transfer::render(cx)),
      Tab::Colima => content.children(sections).child(self.render_colima_extras(cx)),
      Tab::LocalDns => content
        .child(dns::render_status(cx))
        .children(sections)
        .children(dns::render_routes(cx)),
      Tab::Keyboard => content.children(self.render_keys(cx)),
      Tab::Terminal | Tab::Docker | Tab::Kubernetes | Tab::Models | Tab::Tools => content.children(sections),
    }
  }

  /// The settings of every tab that have all words of `query` in them.
  fn render_matches(&self, query: &str, cx: &Context<'_, Self>) -> Div {
    let mut found = v_flex().gap_6();
    let mut is_empty = true;
    for tab in Tab::ALL {
      for (title, mut settings) in sections(tab) {
        settings.retain(|setting| {
          let text = format!("{} {title} {} {}", tab.label(), setting.label, setting.hint).to_lowercase();
          query.split_whitespace().all(|word| text.contains(word))
        });
        if !settings.is_empty() {
          is_empty = false;
          found = found.child(self.render_section(title, &settings, cx));
        }
      }
    }
    found.when(is_empty, |el| {
      el.child(
        div()
          .text_sm()
          .text_color(cx.theme().muted_foreground)
          .child("No setting matches."),
      )
    })
  }
}

impl Render for SettingsView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let tab = open_tab(cx);
    let selected = Tab::ALL.iter().position(|other| *other == tab).unwrap_or(0);
    if tab == Tab::Colima && self.downloads.is_empty() {
      self.downloads = "Measuring…".into();
      Self::measure_downloads(cx);
    }
    let tabs = TabBar::new("settings-tabs")
      .underline()
      .px_4()
      .selected_index(selected)
      .children(Tab::ALL.iter().map(|tab| TabItem::new().label(tab.label())))
      .on_click(cx.listener(|this, ix: &usize, window, cx| {
        cx.set_global(OpenTab(Tab::ALL[*ix]));
        this.recording = None;
        this.filter.update(cx, |filter, cx| filter.set_value("", window, cx));
        cx.notify();
      }));
    let filter = div().w(rems(12.)).child(
      Input::new(&self.filter)
        .aria_label("Find a setting")
        .small()
        .cleanable(true)
        .prefix(Icon::new(AppIcon::Search).small()),
    );
    let query = self.filter.read(cx).value().trim().to_lowercase();
    let content = if query.is_empty() {
      self.render_tab(tab, cx)
    } else {
      self.render_matches(&query, cx)
    };
    v_flex().size_full().child(render_page_header(tabs, filter, cx)).child(
      div()
        .id("settings")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .child(div().max_w(rems(56.)).p_4().child(content)),
    )
  }
}
