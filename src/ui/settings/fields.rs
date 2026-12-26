//! What can be set, and what counts as a valid value.

use std::fmt::Display;
use std::ops::RangeInclusive;
use std::str::FromStr;

use dockside_core::process::find_binary;
use gpui_kit::{App, SharedString};

use crate::services;
use crate::state::{AppSettings, ExternalEditor, TerminalCursorStyle, ThemeName};

pub enum Control {
  Switch(fn(&AppSettings) -> bool, fn(&mut AppSettings, bool)),
  Text {
    /// Shown while it is empty.
    placeholder: fn() -> SharedString,
    get: fn(&AppSettings) -> String,
    /// Fails with what is wrong with the text.
    set: fn(&mut AppSettings, &str) -> Result<(), String>,
  },
  Choice {
    options: fn() -> Vec<SharedString>,
    get: fn(&AppSettings) -> usize,
    set: fn(&mut AppSettings, usize),
  },
}

pub struct Setting {
  pub label: &'static str,
  pub hint: &'static str,
  pub control: Control,
  /// Makes a change take effect, where nothing does so by itself.
  pub apply: Option<fn(&mut App)>,
}

impl Setting {
  const fn new(label: &'static str, hint: &'static str, control: Control) -> Self {
    Self {
      label,
      hint,
      control,
      apply: None,
    }
  }

  const fn then(mut self, apply: fn(&mut App)) -> Self {
    self.apply = Some(apply);
    self
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
  General,
  Terminal,
  Docker,
  Kubernetes,
  Colima,
  Models,
  LocalDns,
  Tools,
  Keyboard,
}

impl Tab {
  pub const ALL: [Self; 9] = [
    Self::General,
    Self::Terminal,
    Self::Docker,
    Self::Kubernetes,
    Self::Colima,
    Self::Models,
    Self::LocalDns,
    Self::Tools,
    Self::Keyboard,
  ];

  pub const fn label(self) -> &'static str {
    match self {
      Self::General => "General",
      Self::Terminal => "Terminal",
      Self::Docker => "Docker",
      Self::Kubernetes => "Kubernetes",
      Self::Colima => "Colima",
      Self::Models => "Models",
      Self::LocalDns => "Local DNS",
      Self::Tools => "Tools",
      Self::Keyboard => "Keyboard",
    }
  }
}

fn number<T>(text: &str, allowed: &RangeInclusive<T>) -> Result<T, String>
where
  T: FromStr + PartialOrd + Display,
{
  let number = text.trim().parse::<T>().ok().filter(|number| allowed.contains(number));
  number.ok_or_else(|| format!("Enter a number from {} to {}", allowed.start(), allowed.end()))
}

fn platform(text: &str) -> Result<String, String> {
  let text = text.trim();
  let parts: Vec<&str> = text.split('/').collect();
  if text.is_empty() || (matches!(parts.len(), 2 | 3) && parts.iter().all(|part| !part.is_empty())) {
    Ok(text.to_string())
  } else {
    Err("Write it like linux/arm64".into())
  }
}

/// It becomes part of a script, so nothing but a program's name or path.
fn shell(text: &str) -> Result<String, String> {
  let text = text.trim();
  let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.');
  if text.bytes().all(is_plain) && !text.starts_with('-') {
    Ok(text.to_string())
  } else {
    Err("Give only its name or path, such as fish".into())
  }
}

fn existing_file(text: &str) -> Result<String, String> {
  let text = text.trim();
  if text.is_empty() || std::path::Path::new(text).is_file() {
    Ok(text.to_string())
  } else {
    Err("There is no such file. Give its full path".into())
  }
}

fn domain(text: &str) -> Result<String, String> {
  let text = text.trim().trim_matches('.').to_ascii_lowercase();
  let is_label = |label: &str| {
    let mut bytes = label.bytes();
    !label.is_empty()
      && label.len() < 64
      && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
      && !label.starts_with('-')
      && !label.ends_with('-')
  };
  if !text.split('.').all(is_label) {
    return Err("Write it like dockside.test".into());
  }
  if text.split('.').next_back() == Some("local") {
    return Err("Names under .local belong to Bonjour".into());
  }
  Ok(text)
}

fn position<T: PartialEq>(all: &[T], value: &T) -> usize {
  all.iter().position(|other| other == value).unwrap_or(0)
}

const PORTS: RangeInclusive<u16> = 1..=65535;

/// A menu of themes that sets one of the fields.
macro_rules! theme {
  ($label:literal, $hint:literal, $field:ident, $allowed:expr) => {
    Setting::new(
      $label,
      $hint,
      Control::Choice {
        options: || {
          let themes = themes($allowed).into_iter();
          themes.map(|theme| theme.display_name().to_string().into()).collect()
        },
        get: |settings| position(&themes($allowed), &settings.$field),
        set: |settings, ix| settings.$field = themes($allowed).swap_remove(ix),
      },
    )
    .then(services::apply_theme)
  };
}

fn themes(is_allowed: fn(&ThemeName) -> bool) -> Vec<ThemeName> {
  ThemeName::all().into_iter().filter(is_allowed).collect()
}

/// A setting that is on or off.
macro_rules! switch {
  ($label:literal, $hint:literal, $field:ident) => {
    Setting::new(
      $label,
      $hint,
      Control::Switch(|settings| settings.$field, |settings, on| settings.$field = on),
    )
  };
}

/// A setting that is a number within limits.
macro_rules! number {
  ($label:literal, $hint:literal, $field:ident, $allowed:expr) => {
    Setting::new(
      $label,
      $hint,
      Control::Text {
        placeholder: SharedString::default,
        get: |settings| settings.$field.to_string(),
        set: |settings, text| {
          settings.$field = number(text, &($allowed))?;
          Ok(())
        },
      },
    )
  };
}

fn general() -> Vec<(&'static str, Vec<Setting>)> {
  let mut window = vec![switch!(
    "Start on the dashboard",
    "Otherwise on the page you left.",
    starts_on_dashboard
  )];
  // Elsewhere closing the window always quits.
  if cfg!(target_os = "macos") {
    window.push(switch!(
      "Quit when the window closes",
      "Otherwise Dockside stays in the menu bar.",
      quits_with_window
    ));
  }
  vec![
    (
      "Appearance",
      vec![
        theme!("Theme", "Also the one for a dark system.", theme, |_| true),
        switch!(
          "Follow the system",
          "Use another theme while the system is light.",
          theme_follows_system
        )
        .then(services::apply_theme),
        theme!("Light theme", "", light_theme, ThemeName::is_light),
        number!(
          "Text size",
          "In pixels. Everything grows and shrinks with it.",
          text_size,
          12.0..=22.0
        )
        .then(services::apply_theme),
      ],
    ),
    ("Window", window),
    (
      "Behavior",
      vec![
        switch!(
          "Ask before deleting",
          "Also before other things that can't be undone, such as killing a container.",
          confirm_destructive
        ),
        switch!(
          "Say when something is done",
          "Failures are always shown.",
          show_notifications
        ),
        number!(
          "Measure every",
          "Seconds between two measurements of what containers use.",
          stats_refresh_interval,
          1..=60
        ),
        number!(
          "Mention wasted space from",
          "In GiB. The dashboard says so when unused images and build caches take more.",
          disk_notice_gb,
          1..=1000
        ),
        Setting::new(
          "Editor",
          "Opens files and folders of containers and machines.",
          Control::Choice {
            options: || {
              let editors = ExternalEditor::all().into_iter();
              editors.map(|editor| editor.display_name().to_string().into()).collect()
            },
            get: |settings| position(&ExternalEditor::all(), &settings.external_editor),
            set: |settings, ix| settings.external_editor = ExternalEditor::all().swap_remove(ix),
          },
        ),
      ],
    ),
    (
      "Logs",
      vec![
        number!(
          "Log lines",
          "How many earlier lines to load when a log is opened.",
          max_log_lines,
          10..=100_000
        ),
        switch!(
          "Timestamps",
          "Start logs with them showing. Each log has a button for them too.",
          log_timestamps
        ),
      ],
    ),
  ]
}

fn terminal() -> Vec<(&'static str, Vec<Setting>)> {
  vec![
    (
      "Text",
      vec![
        Setting::new(
          "Font",
          "The system's monospace font, unless you name another.",
          Control::Text {
            placeholder: || "System monospace".into(),
            get: |settings| settings.terminal_font_family.clone(),
            set: |settings, text| {
              settings.terminal_font_family = text.trim().to_string();
              Ok(())
            },
          },
        ),
        Setting::new(
          "Font size",
          "",
          Control::Text {
            placeholder: || "14".into(),
            get: |settings| settings.terminal_font_size.to_string(),
            set: |settings, text| {
              settings.terminal_font_size = number(text, &(6.0..=48.0))?;
              Ok(())
            },
          },
        ),
        Setting::new(
          "Line height",
          "As a multiple of the font size.",
          Control::Text {
            placeholder: || "1.4".into(),
            get: |settings| settings.terminal_line_height.to_string(),
            set: |settings, text| {
              settings.terminal_line_height = number(text, &(1.0..=3.0))?;
              Ok(())
            },
          },
        ),
      ],
    ),
    (
      "Cursor and history",
      vec![
        Setting::new(
          "Cursor",
          "",
          Control::Choice {
            options: || {
              let styles = TerminalCursorStyle::all().into_iter();
              styles.map(|style| style.display_name().to_string().into()).collect()
            },
            get: |settings| position(&TerminalCursorStyle::all(), &settings.terminal_cursor_style),
            set: |settings, ix| settings.terminal_cursor_style = TerminalCursorStyle::all()[ix],
          },
        ),
        Setting::new(
          "Blinking cursor",
          "",
          Control::Switch(
            |settings| settings.terminal_cursor_blink,
            |settings, on| settings.terminal_cursor_blink = on,
          ),
        ),
        Setting::new(
          "Lines to scroll back",
          "For terminals and logs opened from now on.",
          Control::Text {
            placeholder: || "10000".into(),
            get: |settings| settings.terminal_scrollback_lines.to_string(),
            set: |settings, text| {
              settings.terminal_scrollback_lines = number(text, &(100..=1_000_000))?;
              Ok(())
            },
          },
        ),
      ],
    ),
  ]
}

fn docker() -> Vec<(&'static str, Vec<Setting>)> {
  vec![
    (
      "Engine",
      vec![
      Setting::new(
        "Address",
        "A socket's path, or a URL such as tcp://192.0.2.1:2375. Dockside finds the engine on this computer by itself.",
        Control::Text {
          placeholder: || "Automatic".into(),
          get: |settings| settings.docker_socket.clone(),
          set: |settings, text| {
            settings.docker_socket = text.trim().to_string();
            Ok(())
          },
        },
      )
      .then(services::load_initial_data),
      Setting::new(
        "Platform of pulled images",
        "This computer's own, unless you name another.",
        Control::Text {
          placeholder: || "Automatic".into(),
          get: |settings| settings.default_pull_platform.clone(),
          set: |settings, text| {
            settings.default_pull_platform = platform(text)?;
            Ok(())
          },
        },
      ),
      Setting::new(
        "Show containers of Kubernetes",
        "A cluster on this engine runs each pod in a few of them.",
        Control::Switch(
          |settings| settings.show_kubernetes_containers,
          |settings, on| settings.show_kubernetes_containers = on,
        ),
      )
      .then(services::refresh_containers),
    ],
    ),
    (
      "Containers",
      vec![
        number!(
          "Wait before killing",
          "Seconds a container has to end by itself when it is stopped or restarted.",
          stop_patience,
          0..=3600
        ),
        Setting::new(
          "Shell",
          "Tried first when a terminal opens in a container or pod. Then bash, zsh, ash and sh.",
          Control::Text {
            placeholder: || "bash".into(),
            get: |settings| settings.container_shell.clone(),
            set: |settings, text| {
              settings.container_shell = shell(text)?;
              Ok(())
            },
          },
        ),
      ],
    ),
  ]
}

fn kubernetes() -> Vec<(&'static str, Vec<Setting>)> {
  vec![(
    "Clusters",
    vec![
      Setting::new(
        "Use Kubernetes",
        "Shows clusters and what runs in them in the sidebar.",
        Control::Switch(
          |settings| settings.kubernetes_enabled,
          |settings, on| settings.kubernetes_enabled = on,
        ),
      )
      .then(services::apply_kubernetes),
      Setting::new(
        "Kubeconfig",
        "The file that lists your clusters, if it isn't where kubectl looks.",
        Control::Text {
          placeholder: || "Automatic".into(),
          get: |settings| settings.kubeconfig_path.clone(),
          set: |settings, text| {
            settings.kubeconfig_path = existing_file(text)?;
            Ok(())
          },
        },
      )
      .then(services::apply_kubernetes),
    ],
  )]
}

fn colima() -> Vec<(&'static str, Vec<Setting>)> {
  vec![
    (
      "Machines",
      vec![
        Setting::new(
          "Use Colima",
          "Lists its virtual machines and lets you manage them.",
          Control::Switch(
            |settings| settings.colima_enabled,
            |settings, on| settings.colima_enabled = on,
          ),
        )
        .then(services::refresh_machines),
        Setting::new(
          "Machine to use",
          "Dockside connects to its engine when it starts.",
          Control::Text {
            placeholder: || "default".into(),
            get: |settings| settings.default_colima_profile.clone(),
            set: |settings, text| {
              let name = text.trim();
              settings.default_colima_profile = if name.is_empty() { "default" } else { name }.to_string();
              Ok(())
            },
          },
        ),
      ],
    ),
    (
      "With Dockside",
      vec![
        switch!(
          "Start the machine",
          "When Dockside starts, unless it runs already.",
          colima_starts_with_app
        ),
        switch!(
          "Stop the machine",
          "When Dockside quits. Everything in it stops too.",
          colima_stops_with_app
        ),
      ],
    ),
    (
      "New machines",
      vec![
        Setting::new(
          "Processors",
          "",
          Control::Text {
            placeholder: || "2".into(),
            get: |settings| settings.colima_default_cpus.to_string(),
            set: |settings, text| {
              settings.colima_default_cpus = number(text, &(1..=256))?;
              Ok(())
            },
          },
        ),
        Setting::new(
          "Memory",
          "In GiB.",
          Control::Text {
            placeholder: || "4".into(),
            get: |settings| settings.colima_default_memory_gb.to_string(),
            set: |settings, text| {
              settings.colima_default_memory_gb = number(text, &(1..=2048))?;
              Ok(())
            },
          },
        ),
        Setting::new(
          "Disk",
          "In GiB. It takes only as much space as is used.",
          Control::Text {
            placeholder: || "60".into(),
            get: |settings| settings.colima_default_disk_gb.to_string(),
            set: |settings, text| {
              settings.colima_default_disk_gb = number(text, &(5..=16_384))?;
              Ok(())
            },
          },
        ),
      ],
    ),
  ]
}

fn models() -> Vec<(&'static str, Vec<Setting>)> {
  vec![
    (
      "Ollama",
      vec![
        Setting::new(
          "Ollama address",
          "Where it answers. Docker's own model runner is found by itself.",
          Control::Text {
            placeholder: || "http://127.0.0.1:11434".into(),
            get: |settings| settings.ollama_address.clone(),
            set: |settings, text| {
              settings.ollama_address = text.trim().to_string();
              Ok(())
            },
          },
        )
        .then(services::refresh_models),
      ],
    ),
    (
      "Chats",
      vec![
        Setting::new(
          "Instructions",
          "Given to the model before every chat.",
          Control::Text {
            placeholder: || "Answer briefly.".into(),
            get: |settings| settings.chat_instructions.clone(),
            set: |settings, text| {
              settings.chat_instructions = text.trim().to_string();
              Ok(())
            },
          },
        ),
        Setting::new(
          "Temperature",
          "From 0, always the likeliest answer, to 2. Each model has its own unless you give one.",
          Control::Text {
            placeholder: || "The model's own".into(),
            get: |settings| {
              settings
                .chat_temperature
                .map(|value| value.to_string())
                .unwrap_or_default()
            },
            set: |settings, text| {
              settings.chat_temperature = match text.trim() {
                "" => None,
                text => Some(number(text, &(0.0..=2.0))?),
              };
              Ok(())
            },
          },
        ),
      ],
    ),
  ]
}

/// The path of a command-line tool.
macro_rules! tool {
  ($label:literal, $hint:literal, $name:literal) => {
    Setting::new(
      $label,
      $hint,
      Control::Text {
        placeholder: || {
          let found = find_binary($name);
          found.map_or_else(|| "Not found".into(), |path| path.display().to_string().into())
        },
        get: |settings| settings.tool_paths.get($name).cloned().unwrap_or_default(),
        set: |settings, text| {
          let path = existing_file(text)?;
          if path.is_empty() {
            settings.tool_paths.remove($name);
          } else {
            settings.tool_paths.insert($name.to_string(), path);
          }
          Ok(())
        },
      },
    )
    .then(services::apply_tool_paths)
  };
}

/// What Dockside runs, and where each was found.
fn tools() -> Vec<(&'static str, Vec<Setting>)> {
  vec![(
    "Command-line tools",
    vec![
      tool!("docker", "For Compose, builds and terminals in containers.", "docker"),
      tool!("kubectl", "For terminals in pods.", "kubectl"),
      tool!("helm", "Rolls back and uninstalls Helm releases.", "helm"),
      tool!("colima", "For machines.", "colima"),
      tool!("trivy", "Finds vulnerabilities in images.", "trivy"),
      tool!("hadolint", "Checks Dockerfiles as you write them.", "hadolint"),
    ],
  )]
}

fn local_dns() -> Vec<(&'static str, Vec<Setting>)> {
  vec![(
    super::dns::PORTS,
    vec![
      Setting::new(
        "Names end in",
        "The web container becomes web.dockside.test, for example.",
        Control::Text {
          placeholder: || "dockside.test".into(),
          get: |settings| settings.dns_suffix.clone(),
          set: |settings, text| {
            settings.dns_suffix = domain(text)?;
            Ok(())
          },
        },
      ),
      Setting::new(
        "DNS port",
        "",
        Control::Text {
          placeholder: || "15353".into(),
          get: |settings| settings.dns_port.to_string(),
          set: |settings, text| {
            settings.dns_port = number(text, &PORTS)?;
            Ok(())
          },
        },
      ),
      Setting::new(
        "HTTP port",
        "",
        Control::Text {
          placeholder: || "47080".into(),
          get: |settings| settings.proxy_http_port.to_string(),
          set: |settings, text| {
            settings.proxy_http_port = number(text, &PORTS)?;
            Ok(())
          },
        },
      ),
      Setting::new(
        "HTTPS port",
        "",
        Control::Text {
          placeholder: || "47443".into(),
          get: |settings| settings.proxy_https_port.to_string(),
          set: |settings, text| {
            settings.proxy_https_port = number(text, &PORTS)?;
            Ok(())
          },
        },
      ),
    ],
  )]
}

pub fn sections(tab: Tab) -> Vec<(&'static str, Vec<Setting>)> {
  match tab {
    Tab::General => general(),
    Tab::Terminal => terminal(),
    Tab::Docker => docker(),
    Tab::Kubernetes => kubernetes(),
    Tab::Colima => colima(),
    Tab::Models => models(),
    Tab::LocalDns => local_dns(),
    Tab::Tools => tools(),
    // Drawn by itself.
    Tab::Keyboard => Vec::new(),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn values_that_make_no_sense_are_refused() {
    assert_eq!(number("8", &(1..=60)), Ok(8));
    assert_eq!(number("0", &(1..=60)), Err("Enter a number from 1 to 60".into()));
    assert!(number("", &(1..=60)).is_err());
    assert!(number("99999", &PORTS).is_err());
    assert_eq!(platform(" linux/arm64 "), Ok("linux/arm64".into()));
    assert_eq!(platform(""), Ok(String::new()));
    assert!(platform("arm64").is_err());
    assert_eq!(domain(".Acme.Test."), Ok("acme.test".into()));
    assert!(domain("acme.local").is_err());
    assert!(domain("no spaces").is_err());
    assert_eq!(shell(" /bin/fish "), Ok("/bin/fish".into()));
    assert!(shell("sh; reboot").is_err());
    assert!(shell("$(id)").is_err());
  }

  #[test]
  fn every_setting_accepts_its_own_default() {
    let mut labels = Vec::new();
    for setting in Tab::ALL
      .into_iter()
      .flat_map(sections)
      .flat_map(|(_, settings)| settings)
    {
      let mut settings = AppSettings::default();
      match setting.control {
        Control::Text { get, set, .. } => {
          let value = get(&settings);
          assert_eq!(set(&mut settings, &value), Ok(()), "{}", setting.label);
          assert_eq!(get(&settings), value, "{}", setting.label);
        }
        Control::Choice { options, get, set } => {
          for ix in 0..options().len() {
            set(&mut settings, ix);
            assert_eq!(get(&settings), ix, "{}", setting.label);
          }
        }
        Control::Switch(get, set) => {
          set(&mut settings, true);
          assert!(get(&settings), "{}", setting.label);
          set(&mut settings, false);
          assert!(!get(&settings), "{}", setting.label);
        }
      }
      assert!(!labels.contains(&setting.label), "{} is there twice", setting.label);
      labels.push(setting.label);
    }
  }
}
