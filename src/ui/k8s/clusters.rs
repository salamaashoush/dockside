use dockside_core::kubernetes::KubeContextInfo;
use gpui_kit::component::{
  IconName, WindowExt,
  button::{Button, ButtonVariants},
  dialog::DialogFooter,
};
use gpui_kit::{App, PathPromptOptions, SharedString, Window, prelude::*, px};

use super::cluster_form::ClusterForm;
use crate::assets::AppIcon;
use crate::services;
use crate::state::{ClusterCheck, DetailTab, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::Tone;
use crate::ui::destructive::Destructive;
use crate::ui::prompt::{Field, ask};
use crate::ui::resource::{Action, Cell, ColumnSpec, Create, Fact, Noun, Pane, Resource, Section};

fn is_in_use(context: &KubeContextInfo, cx: &App) -> bool {
  docker_state(cx).read(cx).current_kube_context_name().as_ref() == Some(&context.name)
}

fn connection(context: &KubeContextInfo, cx: &App) -> (SharedString, Tone) {
  let state = docker_state(cx).read(cx);
  match state.cluster_checks.get(&context.name) {
    Some(ClusterCheck::Running) => ("Checking…".into(), Tone::Info),
    Some(ClusterCheck::Reachable(version)) => (format!("Reachable, {version}").into(), Tone::Success),
    Some(ClusterCheck::Failed(_)) => ("Unreachable".into(), Tone::Danger),
    None if is_in_use(context, cx) && state.k8s_available => ("Reachable".into(), Tone::Success),
    None if is_in_use(context, cx) && state.k8s_error.is_some() => ("Unreachable".into(), Tone::Danger),
    None => ("Not checked".into(), Tone::Neutral),
  }
}

fn add(window: &mut Window, cx: &mut App) {
  let form = cx.new(|cx| ClusterForm::new(window, cx));
  window.open_dialog(cx, move |dialog, _, _| {
    let submitted = form.clone();
    dialog.title("Add cluster").w(px(560.)).child(form.clone()).footer(
      DialogFooter::new()
        .child(
          Button::new("cancel")
            .label("Cancel")
            .outline()
            .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .child(
          Button::new("add")
            .label("Add cluster")
            .primary()
            .on_click(move |_, window, cx| {
              if let Some(cluster) = submitted.read(cx).cluster(cx) {
                window.close_dialog(cx);
                services::add_cluster(cluster, cx);
              }
            }),
        ),
    )
  });
}

fn import(_: &mut Window, cx: &mut App) {
  let files = cx.prompt_for_paths(PathPromptOptions {
    files: true,
    directories: false,
    multiple: false,
    prompt: Some("Import".into()),
  });
  cx.spawn(async move |cx| {
    if let Ok(Ok(Some(files))) = files.await
      && let Some(file) = files.into_iter().next()
    {
      cx.update(|cx| services::import_kubeconfig_file(file, cx));
    }
  })
  .detach();
}

fn edit(context: &KubeContextInfo, window: &mut Window, cx: &mut App) {
  let namespace = context.namespace.clone().unwrap_or_default();
  let fields = vec![
    Field::new("Name", &context.name, window, cx),
    Field::new("Namespace", &namespace, window, cx).hint("The one kubectl uses when a command names none."),
  ];
  let original = context.name.clone();
  let submit = move |values: Vec<String>, _: &mut Window, cx: &mut App| {
    services::edit_kube_context(original.clone(), values[0].clone(), values[1].clone(), cx);
  };
  ask(format!("Edit {}", context.name), "Save", fields, submit, window, cx);
}

impl Resource for KubeContextInfo {
  const NOUN: Noun = Noun {
    one: "cluster",
    many: "clusters",
  };
  const ICON: AppIcon = AppIcon::Machine;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 230.),
    ColumnSpec::new("used", "Used by", 170.),
    ColumnSpec::new("connection", "Connection", 200.).secondary(),
    ColumnSpec::new("server", "Server", 260.).secondary(),
    ColumnSpec::new("user", "User", 150.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Info];
  const CREATE: Option<Create> = Some(Create {
    label: "Add cluster…",
    open: add,
  });

  fn id(&self) -> SharedString {
    self.name.clone().into()
  }

  fn title(&self) -> SharedString {
    self.name.clone().into()
  }

  fn cell(&self, column: &'static str, cx: &App) -> Cell {
    match column {
      "name" => Cell::Name(self.name.clone().into()),
      "used" => match (is_in_use(self, cx), self.is_current) {
        (true, true) => Cell::Status("Dockside, kubectl".into(), Tone::Success),
        (true, false) => Cell::Status("Dockside".into(), Tone::Success),
        (false, true) => Cell::Status("kubectl".into(), Tone::Neutral),
        (false, false) => Cell::text(""),
      },
      "connection" => {
        let (label, tone) = connection(self, cx);
        Cell::Status(label, tone)
      }
      "server" => Cell::Code(self.server.clone().into()),
      _ => Cell::text(self.user.clone()),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    None
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    let (label, _) = connection(self, cx);
    let state = docker_state(cx).read(cx);
    let problem = match state.cluster_checks.get(&self.name) {
      Some(ClusterCheck::Failed(error)) => Some(error.clone()),
      None if is_in_use(self, cx) => state.k8s_error.clone(),
      _ => None,
    };
    let mut facts = vec![Fact::new("Connection", label)];
    if let Some(problem) = problem {
      facts.push(Fact::new("Problem", problem));
    }
    facts.extend([
      Fact::optional("Server", Some(self.server.clone())),
      Fact::optional("Cluster entry", Some(self.cluster.clone())),
      Fact::optional("User entry", Some(self.user.clone())),
      Fact::optional("Namespace", self.namespace.clone()),
      Fact::new("Defined in", self.origin.clone()),
    ]);
    vec![Section::Facts(facts)]
  }

  fn actions(&self, cx: &App) -> Vec<Action> {
    let act = |label: &'static str, icon: IconName, run: fn(String, &mut App)| {
      let name = self.name.clone();
      Action::new(label, icon, move |_, cx| run(name.clone(), cx))
    };
    let mut actions = Vec::new();
    if !is_in_use(self, cx) {
      actions.push(act("Switch to it", IconName::Check, services::set_kube_context).prominent());
    }
    actions.push(act("Check connection", IconName::Globe, services::test_kube_connection).prominent());
    if !self.is_current {
      actions.push(act(
        "Use in kubectl too",
        IconName::SquareTerminal,
        services::set_current_kube_context,
      ));
    }
    let context = self.clone();
    actions.push(Action::new("Edit…", AppIcon::Edit, move |window, cx| {
      edit(&context, window, cx);
    }));
    let (copied, removed) = (self.server.clone(), self.name.clone());
    actions.push(Action::new("Copy server address", AppIcon::Copy, move |_, cx| {
      cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(copied.clone()));
    }));
    actions.push(
      Action::new("Remove…", AppIcon::Trash, move |window, cx| {
        Destructive::RemoveKubeContext { name: removed.clone() }.request(window, cx);
      })
      .destructive(),
    );
    actions
  }

  fn collection_actions() -> Vec<Action> {
    vec![
      Action::new("Import kubeconfig…", IconName::File, import),
      Action::new("Check all connections", IconName::Globe, |_, cx| {
        for context in Self::all(cx) {
          services::test_kube_connection(context.name, cx);
        }
      }),
    ]
  }

  fn pane(&self, _tab: DetailTab, _window: &mut Window, _cx: &mut App) -> Option<Pane> {
    None
  }

  fn all(cx: &App) -> Vec<Self> {
    docker_state(cx).read(cx).kube_contexts.clone()
  }

  fn load_state(_cx: &App) -> LoadState {
    // Read from local files at startup, so there is nothing to wait for.
    LoadState::Loaded
  }

  fn refresh(cx: &mut App) {
    services::refresh_kube_contexts(cx);
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Cluster(name) => Some(name.clone().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |context| Selection::Cluster(context.name.clone()));
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::KubeContextsUpdated
        | StateChanged::KubeContextSwitched
        | StateChanged::NodesUpdated
        | StateChanged::SelectionChanged
        | StateChanged::ViewChanged
    )
  }

  fn take_requested_tab(&self, _cx: &mut App) -> Option<DetailTab> {
    None
  }
}
