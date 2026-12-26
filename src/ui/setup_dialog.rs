//! What is needed before anything works, with the next step for whatever is
//! missing. It checks by itself while it is open.

use std::time::Duration;

use dockside_core::colima::ColimaClient;
use dockside_core::platform::Platform;
use dockside_core::process::find_binary;
use gpui_kit::component::{
  ActiveTheme, Icon, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{
  App, ClipboardItem, Context, Div, FontWeight, Render, SharedString, Task, Window, div, prelude::*, rems,
};

use super::shell::DialogShell;
use crate::services;
use crate::state::{CurrentView, docker_state, settings_state};

const CHECK_EVERY: Duration = Duration::from_secs(3);

/// What is on this computer.
#[derive(Debug, Clone, Default)]
struct Facts {
  has_brew: bool,
  has_docker: bool,
  has_colima: bool,
  has_kubectl: bool,
  /// Colima's machines, and whether each runs.
  machines: Vec<(String, bool)>,
  /// What installs packages here, on Linux.
  package_manager: Option<&'static str>,
}

impl Facts {
  /// Takes a moment, so not on the main thread.
  fn gather() -> Self {
    let machines = if find_binary("colima").is_some() {
      ColimaClient::list_briefly().unwrap_or_default()
    } else {
      Vec::new()
    };
    let has = |name: &str| find_binary(name).is_some();
    Self {
      has_brew: has("brew"),
      has_docker: has("docker"),
      has_colima: has("colima"),
      has_kubectl: has("kubectl"),
      machines: machines
        .into_iter()
        .map(|vm| (vm.name.clone(), vm.status.is_running()))
        .collect(),
      package_manager: ["apt", "dnf", "pacman", "zypper"].into_iter().find(|name| has(name)),
    }
  }
}

/// How the engine and the cluster answer.
#[derive(Debug, Clone, Default)]
struct Answers {
  docker: Option<Result<(), String>>,
  /// Unless Kubernetes is turned off.
  cluster: Option<Result<(), String>>,
  machine: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Fix {
  /// To be run in a terminal.
  Command(String),
  StartMachine(String),
  CreateMachine,
  StartDocker,
  OpenClusters,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
  title: &'static str,
  is_done: bool,
  /// What to know about it while it isn't.
  hint: String,
  fixes: Vec<Fix>,
}

impl Step {
  fn new(title: &'static str, is_done: bool, hint: impl Into<String>, fixes: Vec<Fix>) -> Self {
    Self {
      title,
      is_done,
      hint: hint.into(),
      fixes,
    }
  }
}

fn command(text: impl Into<String>) -> Fix {
  Fix::Command(text.into())
}

fn colima_steps(facts: &Facts, answers: &Answers) -> Vec<Step> {
  let brew = r#"/bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)""#;
  let mut steps = Vec::new();
  let has_tools = facts.has_docker && facts.has_colima;
  if !facts.has_brew && !has_tools {
    steps.push(Step::new(
      "Homebrew",
      false,
      "Installs the rest. Run this in a terminal.",
      vec![command(brew)],
    ));
  }
  steps.push(Step::new(
    "Colima",
    facts.has_colima,
    "Runs Docker in a small virtual machine.",
    vec![command("brew install colima")],
  ));
  steps.push(Step::new(
    "Docker's command line",
    facts.has_docker,
    "Dockside needs it for Compose, builds and terminals.",
    vec![command("brew install docker docker-compose docker-buildx")],
  ));
  if facts.has_colima {
    let is_running = facts.machines.iter().any(|(_, is_running)| *is_running);
    let chosen = facts.machines.iter().find(|(name, _)| *name == answers.machine);
    let (hint, fix) = match chosen.or(facts.machines.first()) {
      Some((name, _)) => (format!("“{name}” is stopped."), Fix::StartMachine(name.clone())),
      None => ("There is none yet.".to_string(), Fix::CreateMachine),
    };
    steps.push(Step::new("A running machine", is_running, hint, vec![fix]));
  }
  steps
}

fn native_steps(facts: &Facts, answers: &Answers) -> Vec<Step> {
  let install = match facts.package_manager {
    Some("apt") => "sudo apt install docker.io docker-compose-v2 docker-buildx",
    Some("dnf") => "sudo dnf install moby-engine docker-compose",
    Some("pacman") => "sudo pacman -S docker docker-compose docker-buildx",
    Some("zypper") => "sudo zypper install docker docker-compose",
    _ => "curl -fsSL https://get.docker.com | sh",
  };
  let mut steps = vec![Step::new(
    "Docker",
    facts.has_docker,
    "Run this in a terminal.",
    vec![command(install)],
  )];
  let is_refused = |answer: &Result<(), String>| {
    answer
      .as_ref()
      .is_err_and(|error| error.to_lowercase().contains("permission denied"))
  };
  if answers.docker.as_ref().is_some_and(is_refused) {
    steps.push(Step::new(
      "Permission to use it",
      false,
      "Whoever is in the docker group controls this computer. Log out and in again afterwards.",
      vec![command("sudo usermod -aG docker $USER")],
    ));
  }
  steps
}

fn windows_steps(facts: &Facts) -> Vec<Step> {
  vec![
    Step::new(
      "Docker in WSL",
      facts.has_docker,
      "Dockside uses Docker inside a Linux distribution. Yours may have another name than Ubuntu.",
      vec![
        command("wsl --install -d Ubuntu"),
        command("wsl -d Ubuntu -e sudo apt install docker.io"),
      ],
    ),
    Step::new(
      "An address to reach it",
      false,
      "Put this in /etc/docker/daemon.json there and restart Docker. Only this computer can use the address.",
      vec![command(
        r#"{ "hosts": ["unix:///var/run/docker.sock", "tcp://127.0.0.1:2375"] }"#,
      )],
    ),
  ]
}

/// What it takes, in the order to do it.
fn steps(platform: Platform, facts: &Facts, answers: &Answers) -> Vec<Step> {
  let is_connected = matches!(answers.docker, Some(Ok(())));
  let mut steps = match platform {
    Platform::MacOS => colima_steps(facts, answers),
    Platform::Linux | Platform::WindowsWsl2 => native_steps(facts, answers),
    Platform::Windows => windows_steps(facts),
  };
  if is_connected {
    // An engine that answers is all it takes, wherever it comes from.
    steps.retain(|step| step.is_done || step.title == "Docker's command line");
  }
  let why = match &answers.docker {
    Some(Err(error)) => error.clone(),
    _ => "Nothing has answered yet.".into(),
  };
  let start = matches!(platform, Platform::Linux | Platform::WindowsWsl2) && facts.has_docker;
  let fixes = if start { vec![Fix::StartDocker] } else { Vec::new() };
  steps.push(Step::new("Connected to Docker", is_connected, why, fixes));
  if let Some(cluster) = &answers.cluster {
    steps.push(Step::new(
      "kubectl",
      facts.has_kubectl,
      "Dockside needs it for terminals in pods.",
      vec![command(match platform {
        Platform::MacOS => "brew install kubectl",
        _ => "sudo snap install kubectl --classic",
      })],
    ));
    let why = cluster.as_ref().err().cloned().unwrap_or_default();
    steps.push(Step::new(
      "Connected to the cluster",
      cluster.is_ok(),
      why,
      vec![Fix::OpenClusters],
    ));
  }
  steps
}

pub struct SetupDialog {
  /// Nothing until the first look has finished.
  facts: Option<Facts>,
  _checking: Task<()>,
}

impl SetupDialog {
  fn new(cx: &mut Context<'_, Self>) -> Self {
    let checking = cx.spawn(async move |this, cx| {
      loop {
        let facts = cx.background_executor().spawn(async { Facts::gather() }).await;
        let is_open = this.update(cx, |this, cx| {
          let is_ready = facts.machines.iter().any(|(_, is_running)| *is_running);
          let was_ready = this
            .facts
            .as_ref()
            .is_some_and(|facts| facts.machines.iter().any(|(_, is_running)| *is_running));
          this.facts = Some(facts);
          let is_connected = docker_state(cx).read(cx).docker_info.is_some();
          if is_ready && !was_ready && !is_connected {
            services::load_initial_data(cx);
          }
          cx.notify();
        });
        if is_open.is_err() {
          break;
        }
        cx.background_executor().timer(CHECK_EVERY).await;
      }
    });
    Self {
      facts: None,
      _checking: checking,
    }
  }
}

fn answers(cx: &App) -> Answers {
  let state = docker_state(cx).read(cx);
  let settings = &settings_state(cx).read(cx).settings;
  let docker = match &state.docker_error {
    Some(error) => Some(Err(error.clone())),
    None => state.docker_info.is_some().then_some(Ok(())),
  };
  let cluster = settings.kubernetes_enabled.then(|| match &state.k8s_error {
    Some(error) => Err(error.clone()),
    None if state.k8s_available => Ok(()),
    None => Err("It hasn't answered yet.".to_string()),
  });
  Answers {
    docker,
    cluster,
    machine: settings.default_colima_profile.clone(),
  }
}

fn render_fix(ix: usize, fix: &Fix, cx: &App) -> Div {
  let theme = cx.theme();
  let button = |label: &'static str| Button::new(("fix", ix)).label(label).primary().small();
  match fix {
    Fix::Command(text) => {
      let copied = text.clone();
      h_flex()
        .gap_2()
        .pl_3()
        .pr_1()
        .py_1()
        .rounded(theme.radius)
        .bg(theme.secondary)
        .child(
          div()
            .flex_1()
            .min_w_0()
            .text_sm()
            .font_family(theme.mono_font_family.clone())
            .child(text.clone()),
        )
        .child(
          Button::new(("copy", ix))
            .icon(IconName::Copy)
            .ghost()
            .small()
            .tooltip("Copy")
            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
        )
    }
    Fix::StartMachine(name) => {
      let name = name.clone();
      h_flex().child(button("Start it").on_click(move |_, _, cx| services::start_machine(&name, cx)))
    }
    Fix::CreateMachine => {
      h_flex().child(button("Create one…").on_click(|_, window, cx| super::machines::open_create_dialog(window, cx)))
    }
    Fix::StartDocker => h_flex().child(button("Start Docker").on_click(|_, _, cx| services::start_docker_daemon(cx))),
    Fix::OpenClusters => h_flex().child(button("Show clusters").on_click(|_, window, cx| {
      use gpui_kit::component::WindowExt;
      window.close_dialog(cx);
      services::set_view(CurrentView::Clusters, cx);
    })),
  }
}

fn render_step(step: &Step, is_next: bool, first_fix: usize, cx: &App) -> Div {
  let theme = cx.theme();
  let (icon, color) = if step.is_done {
    (IconName::CircleCheck, theme.success)
  } else if is_next {
    (IconName::CircleAlert, theme.warning)
  } else {
    (IconName::Minus, theme.muted_foreground)
  };
  let title: SharedString = step.title.into();
  h_flex()
    .items_start()
    .gap_3()
    .child(
      h_flex()
        .h_5()
        .flex_shrink_0()
        .child(Icon::new(icon).small().text_color(color)),
    )
    .child(
      v_flex()
        .flex_1()
        .min_w_0()
        .gap_2()
        .child(
          div()
            .text_sm()
            .when(is_next, |el| el.font_weight(FontWeight::SEMIBOLD))
            .when(!is_next && !step.is_done, |el| el.text_color(theme.muted_foreground))
            .child(title),
        )
        .when(is_next, |el| {
          let fixes = step.fixes.iter().enumerate();
          el.child(
            div()
              .text_sm()
              .text_color(theme.muted_foreground)
              .child(step.hint.clone()),
          )
          .children(fixes.map(|(ix, fix)| render_fix(first_fix + ix, fix, cx)))
        }),
    )
}

impl Render for SetupDialog {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let Some(facts) = &self.facts else {
      return div()
        .min_h(rems(8.))
        .text_sm()
        .text_color(muted)
        .child("Looking at what is installed…");
    };
    let steps = steps(Platform::detect(), facts, &answers(cx));
    let next = steps.iter().position(|step| !step.is_done);
    let summary = match next {
      Some(_) => "Dockside checks again by itself while this is open.",
      None => "Everything is ready.",
    };
    v_flex()
      .min_h(rems(8.))
      .gap_4()
      .child(div().text_sm().text_color(muted).child(summary))
      .children(
        steps
          .iter()
          .enumerate()
          .map(|(ix, step)| render_step(step, next == Some(ix), ix * 10, cx)),
      )
  }
}

pub fn open(window: &mut Window, cx: &mut App) {
  let setup = cx.new(SetupDialog::new);
  DialogShell::new("Get started").width(560.).show(setup, window, cx);
}

#[cfg(test)]
mod tests {
  use super::*;

  fn next(platform: Platform, facts: &Facts, answers: &Answers) -> Option<Step> {
    steps(platform, facts, answers).into_iter().find(|step| !step.is_done)
  }

  #[test]
  fn a_new_mac_is_led_through_in_order() {
    let mut answers = Answers {
      machine: "default".into(),
      ..Answers::default()
    };
    let mut facts = Facts::default();
    let title = |facts: &Facts, answers: &Answers| next(Platform::MacOS, facts, answers).map(|step| step.title);
    assert_eq!(title(&facts, &answers), Some("Homebrew"));
    facts.has_brew = true;
    assert_eq!(title(&facts, &answers), Some("Colima"));
    facts.has_colima = true;
    assert_eq!(title(&facts, &answers), Some("Docker's command line"));
    facts.has_docker = true;
    assert_eq!(
      next(Platform::MacOS, &facts, &answers).unwrap().fixes,
      [Fix::CreateMachine]
    );
    facts.machines = vec![("other".into(), false), ("default".into(), false)];
    assert_eq!(
      next(Platform::MacOS, &facts, &answers).unwrap().fixes,
      [Fix::StartMachine("default".into())]
    );
    facts.machines[1].1 = true;
    assert_eq!(title(&facts, &answers), Some("Connected to Docker"));
    answers.docker = Some(Ok(()));
    assert_eq!(title(&facts, &answers), None);
  }

  #[test]
  fn linux_explains_a_refused_connection() {
    let facts = Facts {
      has_docker: true,
      package_manager: Some("apt"),
      ..Facts::default()
    };
    let mut answers = Answers {
      docker: Some(Err("Permission denied (os error 13)".into())),
      ..Answers::default()
    };
    let step = next(Platform::Linux, &facts, &answers).unwrap();
    assert_eq!(step.title, "Permission to use it");
    answers.docker = Some(Err("Connection refused".into()));
    let step = next(Platform::Linux, &facts, &answers).unwrap();
    assert_eq!(step.fixes, [Fix::StartDocker]);
  }

  #[test]
  fn windows_never_offers_docker_to_the_network() {
    for step in steps(Platform::Windows, &Facts::default(), &Answers::default()) {
      for fix in step.fixes {
        assert!(!matches!(fix, Fix::Command(text) if text.contains("0.0.0.0")));
      }
    }
  }
}
