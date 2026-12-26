//! Settings of the Docker engine on this computer. The form and the file show
//! the same thing, so what one changes the other has.

use std::collections::HashMap;

use dockside_core::docker::{DaemonConfig, DaemonConfigFile};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Sizable, WindowExt, v_flex};
use gpui_kit::{AnyElement, App, Context, Entity, Render, Subscription, Window, div, prelude::*, rems};
use serde_json::{Value, json};

use crate::services;
use crate::ui::components::{form_row, form_rows};
use crate::ui::shell::DialogShell;

#[derive(Clone, Copy)]
enum Kind {
  /// On or off, and which of them it is when the file doesn't say.
  Switch(bool),
  Text,
  /// Several, separated by commas.
  List,
  Number,
}

struct Field {
  label: &'static str,
  hint: &'static str,
  /// Where the file has it.
  path: &'static str,
  placeholder: &'static str,
  kind: Kind,
}

const fn field(label: &'static str, hint: &'static str, path: &'static str, kind: Kind) -> Field {
  Field {
    label,
    hint,
    path,
    placeholder: "",
    kind,
  }
}

impl Field {
  const fn like(mut self, placeholder: &'static str) -> Self {
    self.placeholder = placeholder;
    self
  }

  /// What the form shows for what the file says.
  fn text(&self, config: &DaemonConfig) -> String {
    match config.get(self.path) {
      Some(Value::String(text)) => text.clone(),
      Some(Value::Array(items)) => {
        let items: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
        items.join(", ")
      }
      Some(Value::Number(number)) => number.to_string(),
      _ => String::new(),
    }
  }

  /// Put `text` where the file has it. Nothing typed takes it out.
  fn store(&self, text: &str, config: &mut DaemonConfig) -> Result<(), String> {
    let text = text.trim();
    let value = match self.kind {
      _ if text.is_empty() => None,
      Kind::List => {
        let items = text.split(',').map(str::trim).filter(|item| !item.is_empty());
        Some(json!(items.collect::<Vec<_>>()))
      }
      Kind::Number => {
        let number: u32 = text.parse().map_err(|_| format!("{} has to be a number", self.label))?;
        Some(json!(number))
      }
      Kind::Text | Kind::Switch(_) => Some(json!(text)),
    };
    config.set(self.path, value);
    Ok(())
  }
}

type Group = (&'static str, &'static [Field]);

const TABS: &[(&str, &[Group])] = &[
  (
    "Images",
    &[
      (
        "Registries",
        &[
          field(
            "Mirrors",
            "Asked for images before Docker Hub.",
            "registry-mirrors",
            Kind::List,
          )
          .like("https://mirror.example.com"),
          field(
            "Insecure registries",
            "Used without checking who answers. Only for ones on your own network.",
            "insecure-registries",
            Kind::List,
          )
          .like("registry.example.com:5000"),
        ],
      ),
      (
        "Transfers",
        &[
          field(
            "Downloads at once",
            "Layers of one pull.",
            "max-concurrent-downloads",
            Kind::Number,
          )
          .like("3"),
          field(
            "Uploads at once",
            "Layers of one push.",
            "max-concurrent-uploads",
            Kind::Number,
          )
          .like("5"),
        ],
      ),
    ],
  ),
  (
    "Network",
    &[
      (
        "Proxy",
        &[
          field("HTTP", "", "proxies/http-proxy", Kind::Text).like("http://proxy.example.com:8080"),
          field("HTTPS", "", "proxies/https-proxy", Kind::Text).like("http://proxy.example.com:8080"),
          field(
            "Not for",
            "Hosts the engine reaches directly.",
            "proxies/no-proxy",
            Kind::Text,
          )
          .like("localhost,.example.com"),
        ],
      ),
      (
        "Containers",
        &[
          field("Name servers", "Asked by containers.", "dns", Kind::List).like("192.0.2.53"),
          field(
            "Forward packets",
            "Without this containers reach only this computer.",
            "ip-forward",
            Kind::Switch(true),
          ),
          field(
            "Manage the firewall",
            "Without this published ports need rules of your own.",
            "iptables",
            Kind::Switch(true),
          ),
          field(
            "Userland proxy",
            "Lets this computer reach published ports by its own address.",
            "userland-proxy",
            Kind::Switch(true),
          ),
        ],
      ),
    ],
  ),
  (
    "Logs",
    &[(
      "Logs of containers",
      &[
        field(
          "Kept by",
          "Applies to containers created from now on.",
          "log-driver",
          Kind::Text,
        )
        .like("json-file"),
        field(
          "Size of a file",
          "Without a limit one container can fill the disk.",
          "log-opts/max-size",
          Kind::Text,
        )
        .like("10m"),
        field("Files kept", "", "log-opts/max-file", Kind::Text).like("3"),
      ],
    )],
  ),
  (
    "Engine",
    &[(
      "Engine",
      &[
        field(
          "Keep containers running",
          "While Docker restarts or is updated.",
          "live-restore",
          Kind::Switch(false),
        ),
        field(
          "Wait before killing",
          "Seconds containers have to end by themselves when Docker stops.",
          "shutdown-timeout",
          Kind::Number,
        )
        .like("15"),
        field("Experimental features", "", "experimental", Kind::Switch(false)),
        field(
          "Log everything",
          "For finding out what is wrong.",
          "debug",
          Kind::Switch(false),
        ),
      ],
    )],
  ),
];

fn all_fields() -> impl Iterator<Item = &'static Field> {
  let groups = TABS.iter().flat_map(|(_, groups)| groups.iter());
  groups.flat_map(|(_, fields)| fields.iter())
}

pub struct HostDialog {
  file: DaemonConfigFile,
  config: DaemonConfig,
  tab: usize,
  inputs: HashMap<&'static str, Entity<InputState>>,
  editor: Entity<EditorState>,
  error: Option<String>,
  _typed: Vec<Subscription>,
}

impl HostDialog {
  fn new(file: DaemonConfigFile, config: DaemonConfig, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let mut inputs = HashMap::new();
    let mut typed = Vec::new();
    for field in all_fields().filter(|field| !matches!(field.kind, Kind::Switch(_))) {
      let input = cx.new(|cx| {
        InputState::new(window, cx)
          .placeholder(field.placeholder)
          .default_value(field.text(&config))
      });
      typed.push(cx.subscribe(&input, |this, input, event, cx| {
        if !matches!(event, InputEvent::Change) {
          return;
        }
        let field = all_fields().find(|field| this.inputs.get(field.path) == Some(&input));
        if let Some(field) = field {
          this.error = field.store(&input.read(cx).value(), &mut this.config).err();
          cx.notify();
        }
      }));
      inputs.insert(field.path, input);
    }
    let editor = cx.new(|cx| {
      EditorState::new(window, cx)
        .language("json")
        .default_value(config.to_text())
    });
    Self {
      file,
      config,
      tab: 0,
      inputs,
      editor,
      error: None,
      _typed: typed,
    }
  }

  fn shows_file(&self) -> bool {
    self.tab == TABS.len()
  }

  /// Take over what was written in the file's editor. Fails while it is
  /// broken, which has to be put right first.
  fn take_file(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> bool {
    let text = self.editor.read(cx).value();
    match DaemonConfig::parse(&text) {
      Ok(config) => {
        self.config = config;
        self.error = None;
        for field in all_fields() {
          if let Some(input) = self.inputs.get(field.path) {
            let text = field.text(&self.config);
            input.update(cx, |input, cx| input.set_value(text, window, cx));
          }
        }
        true
      }
      Err(err) => {
        self.error = Some(format!("The file isn't right yet: {err:#}"));
        cx.notify();
        false
      }
    }
  }

  fn open_tab(&mut self, tab: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
    if self.shows_file() && tab != self.tab && !self.take_file(window, cx) {
      return;
    }
    if tab == TABS.len() && !self.shows_file() {
      let text = self.config.to_text();
      self.editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
    }
    self.tab = tab;
    cx.notify();
  }

  fn save(&mut self, restart: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
    if self.shows_file() && !self.take_file(window, cx) {
      return;
    }
    if self.error.is_some() {
      return;
    }
    let handle = window.window_handle();
    let close = move |is_saved: bool, cx: &mut App| {
      if is_saved {
        let _ = handle.update(cx, |_, window, cx| window.close_dialog(cx));
      }
    };
    services::save_daemon_config(self.file.clone(), self.config.clone(), restart, close, cx);
  }

  fn render_field(&self, field: &'static Field, cx: &Context<'_, Self>) -> gpui_kit::Div {
    let control: AnyElement = match field.kind {
      Kind::Switch(default) => {
        let is_on = self.config.get(field.path).and_then(Value::as_bool).unwrap_or(default);
        Switch::new(field.path)
          .accessibility_label(field.label)
          .checked(is_on)
          .on_click(cx.listener(move |this, on: &bool, _, cx| {
            this.config.set(field.path, (*on != default).then(|| json!(on)));
            cx.notify();
          }))
          .into_any_element()
      }
      Kind::Text | Kind::List | Kind::Number => {
        let input = self.inputs.get(field.path);
        div()
          .w(rems(17.))
          .children(input.map(|input| Input::new(input).aria_label(field.label).small()))
          .into_any_element()
      }
    };
    form_row(field.label, field.hint, control, cx)
  }
}

impl Render for HostDialog {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let labels = TABS.iter().map(|(label, _)| *label).chain(["File"]);
    let tabs = TabBar::new("engine-tabs")
      .underline()
      .selected_index(self.tab)
      .children(labels.map(|label| Tab::new().label(label)))
      .on_click(cx.listener(|this, ix: &usize, window, cx| this.open_tab(*ix, window, cx)));
    let content = match TABS.get(self.tab) {
      Some((_, groups)) => {
        let groups = groups.iter().map(|(title, fields)| {
          let rows = fields.iter().map(|field| self.render_field(field, cx));
          form_rows(title, rows.collect(), cx)
        });
        v_flex().gap_5().children(groups).into_any_element()
      }
      None => v_flex()
        .size_full()
        .gap_2()
        .child(
          div()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(self.file.path().display().to_string()),
        )
        .child(div().flex_1().min_h_0().child(Editor::new(&self.editor).size_full()))
        .into_any_element(),
    };
    v_flex()
      .gap_4()
      .child(tabs)
      .child(
        div()
          .id("engine-settings")
          .h(rems(26.))
          .overflow_y_scrollbar()
          .child(content),
      )
      .children(
        self
          .error
          .clone()
          .map(|error| div().text_sm().text_color(cx.theme().danger).child(error)),
      )
  }
}

pub fn open(window: &mut Window, cx: &mut App) {
  let file = services::daemon_config_file(cx);
  let config = file.read().and_then(|text| DaemonConfig::parse(&text));
  let config = match config {
    Ok(config) => config,
    Err(err) => {
      // Starting from nothing would throw away what is in there.
      let path = file.path().display();
      services::report_failure(format!("Put {path} right by hand first: {err:#}"), cx);
      return;
    }
  };
  let form = cx.new(|cx| HostDialog::new(file, config, window, cx));
  let (saved, restarted) = (form.clone(), form.clone());
  DialogShell::new("Docker engine settings")
    .width(680.)
    .other("Save", move |window, cx| {
      saved.update(cx, |form, cx| form.save(false, window, cx));
    })
    .confirm("Save and restart", move |window, cx| {
      restarted.update(cx, |form, cx| form.save(true, window, cx));
    })
    .show(form, window, cx);
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn fields_give_back_what_they_store() {
    for field in all_fields() {
      let typed = match field.kind {
        Kind::Switch(_) => continue,
        Kind::Number => "7",
        Kind::Text => "10m",
        Kind::List => "a.example.com, b.example.com",
      };
      let mut config = DaemonConfig::default();
      field.store(typed, &mut config).unwrap();
      assert_eq!(field.text(&config), typed, "{}", field.label);
      field.store(" ", &mut config).unwrap();
      assert_eq!(config, DaemonConfig::default(), "{}", field.label);
    }
  }

  #[test]
  fn a_number_has_to_be_one() {
    let field = all_fields().find(|field| matches!(field.kind, Kind::Number)).unwrap();
    assert!(field.store("many", &mut DaemonConfig::default()).is_err());
  }
}
