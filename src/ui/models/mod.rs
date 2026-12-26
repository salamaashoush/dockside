//! AI models that run on this computer.

mod api;
mod chat;
mod get_model;

use dockside_core::docker::{MODEL_RUNNER_CONTAINER, format_bytes};
use dockside_core::models::{ModelInfo, RunnerKind};
use gpui_kit::component::{Icon, IconName, Sizable, button::Button, button::ButtonVariants, h_flex};
use gpui_kit::{AnyElement, App, ClipboardItem, SharedString, Window, prelude::*};

use self::api::ApiPane;
use self::chat::ChatPane;
pub use self::get_model::open_get_model_dialog;
use crate::assets::AppIcon;
use crate::services;
use crate::state::{CurrentView, DetailTab, DockerRunner, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::Tone;
use crate::ui::destructive::Destructive;
use crate::ui::resource::{Action, BulkAction, Cell, ColumnSpec, Create, Fact, Noun, Pane, Resource, Section, message};

/// A model's name is only unique within its runner.
fn id(runner: RunnerKind, name: &str) -> String {
  format!("{}/{name}", runner.name())
}

fn find(id: &str, cx: &App) -> Option<ModelInfo> {
  let models = &docker_state(cx).read(cx).models;
  models
    .iter()
    .find(|model| self::id(model.runner, &model.name) == id)
    .cloned()
}

fn tokens(count: u64) -> String {
  match count {
    0..1024 => count.to_string(),
    _ => format!("{}K", count / 1024),
  }
}

fn open_runner_logs(_: &mut Window, cx: &mut App) {
  let containers = &docker_state(cx).read(cx).containers;
  let runner = containers
    .iter()
    .find(|container| container.name == MODEL_RUNNER_CONTAINER);
  if let Some(id) = runner.map(|container| container.id.clone()) {
    services::open_container_tab(&id, DetailTab::Logs, cx);
  }
}

impl Resource for ModelInfo {
  const NOUN: Noun = Noun {
    one: "model",
    many: "models",
  };
  const ICON: AppIcon = AppIcon::Image;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 240.),
    ColumnSpec::new("status", "Status", 130.),
    ColumnSpec::new("parameters", "Parameters", 120.).secondary(),
    ColumnSpec::new("quantization", "Quantization", 130.).secondary(),
    ColumnSpec::new("size", "Size", 110.).secondary(),
    ColumnSpec::new("runner", "Runs in", 110.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Chat, DetailTab::Info, DetailTab::Api];
  const CREATE: Option<Create> = Some(Create {
    label: "Get model…",
    open: open_get_model_dialog,
  });

  fn id(&self) -> SharedString {
    id(self.runner, &self.name).into()
  }

  fn title(&self) -> SharedString {
    self.name.clone().into()
  }

  fn cell(&self, column: &'static str, _: &App) -> Cell {
    match column {
      "name" => Cell::Name(self.title()),
      "status" if self.is_loaded => Cell::Status("In memory".into(), Tone::Success),
      "status" => Cell::Status("Ready".into(), Tone::Neutral),
      "parameters" => Cell::Ranked(self.parameters.clone().into(), parameter_count(&self.parameters)),
      "quantization" => Cell::text(self.quantization.clone()),
      "size" => {
        let size = self.size.unwrap_or(0);
        let label = self.size.map(format_bytes).unwrap_or_default();
        Cell::Ranked(label.into(), i64::try_from(size).unwrap_or(i64::MAX))
      }
      _ => Cell::text(self.runner.name()),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    self.is_loaded.then(|| ("In memory".into(), Tone::Success))
  }

  fn sections(&self, _: &App) -> Vec<Section> {
    let text = |value: &str| (!value.is_empty()).then(|| value.to_string());
    let modified = self.modified.and_then(|time| jiff::Timestamp::from_second(time).ok());
    let modified = modified.map(|time| time.strftime("%Y-%m-%d").to_string());
    vec![Section::Facts(vec![
      Fact::new(
        "Status",
        if self.is_loaded {
          "In memory"
        } else {
          "Loads when asked"
        },
      ),
      Fact::optional("Parameters", text(&self.parameters)),
      Fact::optional("Quantization", text(&self.quantization)),
      Fact::optional("Size", self.size.map(format_bytes)),
      Fact::optional(
        "Context",
        self.context_length.map(|length| format!("{} tokens", tokens(length))),
      ),
      Fact::optional("Family", text(&self.family)),
      Fact::optional("Format", text(&self.format)),
      Fact::optional("Published", modified),
      Fact::new("Runs in", self.runner.name()),
      Fact::optional("Digest", text(&self.digest)),
    ])]
  }

  fn actions(&self, _: &App) -> Vec<Action> {
    let (kind, name) = (self.runner, self.name.clone());
    let update = name.clone();
    let mut actions = vec![Action::new(
      "Check for a newer version",
      AppIcon::Refresh,
      move |_, cx| {
        services::pull_model(kind, &update, cx);
      },
    )];
    if self.is_loaded {
      let name = name.clone();
      let unload = Action::new("Free its memory", AppIcon::Stop, move |_, cx| {
        services::unload_model(kind, name.clone(), cx);
      });
      actions.insert(0, unload.prominent());
    }
    let copied = name.clone();
    actions.push(Action::new("Copy name", AppIcon::Copy, move |_, cx| {
      cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
    }));
    let delete = Destructive::DeleteModels {
      models: vec![(kind, name)],
    };
    actions.push(
      Action::new("Delete…", AppIcon::Trash, move |window, cx| {
        delete.clone().request(window, cx);
      })
      .destructive(),
    );
    actions
  }

  fn bulk_actions() -> Vec<BulkAction> {
    vec![
      BulkAction::new("Delete…", AppIcon::Trash, |ids, window, cx| {
        let models = ids.iter().filter_map(|id| find(id, cx));
        let models = models.map(|model| (model.runner, model.name)).collect();
        Destructive::DeleteModels { models }.request(window, cx);
      })
      .destructive(),
    ]
  }

  fn collection_actions() -> Vec<Action> {
    vec![
      Action::new("Runner logs", AppIcon::Logs, open_runner_logs),
      Action::new("Remove the runner…", AppIcon::Trash, |window, cx| {
        Destructive::RemoveModelRunner { with_models: false }.request(window, cx);
      })
      .destructive(),
      Action::new("Remove it and its models…", AppIcon::Trash, |window, cx| {
        Destructive::RemoveModelRunner { with_models: true }.request(window, cx);
      })
      .destructive(),
    ]
  }

  fn collection_note(cx: &App) -> Option<String> {
    let models = &docker_state(cx).read(cx).models;
    let loaded = models.iter().filter(|model| model.is_loaded).count();
    let size: u64 = models.iter().filter_map(|model| model.size).sum();
    (size > 0).then(|| format!("{}, {loaded} in memory", format_bytes(size)))
  }

  fn render_empty(cx: &App) -> Option<AnyElement> {
    let state = docker_state(cx).read(cx);
    let has_runner = !state.model_runners.is_empty();
    let icon = || Icon::new(IconName::Bot);
    let button = |label: &'static str, run: fn(&mut Window, &mut App)| {
      h_flex().pt_2().child(
        Button::new(label)
          .label(label)
          .primary()
          .small()
          .on_click(move |_, window, cx| run(window, cx)),
      )
    };
    let empty = match &state.docker_runner {
      _ if has_runner => message(
        icon(),
        "No models yet",
        "Get one to chat with it here, or to use it from your own programs.",
        cx,
      )
      .child(button("Get model…", open_get_model_dialog)),
      DockerRunner::Stopped => message(icon(), "The model runner is stopped", "Start it to see its models.", cx)
        .child(button("Start it", |_, cx| services::start_model_runner(cx))),
      DockerRunner::NoEngine => message(
        icon(),
        "Models need an engine",
        "They run in a container. Start a machine, or install Ollama, which Dockside finds by itself.",
        cx,
      )
      .child(button("Show machines", |_, cx| {
        services::set_view(CurrentView::Machines, cx);
      })),
      DockerRunner::Failed(problem) => message(icon(), "Couldn't look for a model runner", problem.clone(), cx),
      DockerRunner::Missing | DockerRunner::Ready(_) => message(
        icon(),
        "Run AI models on this computer",
        "Docker's model runner keeps them in a container and never sends your questions anywhere. \
         Setting it up downloads about 1 GB. If you use Ollama, its models show up here too.",
        cx,
      )
      .child(button("Set up", |_, cx| services::set_up_model_runner(cx))),
    };
    Some(empty.into_any_element())
  }

  fn poll(cx: &mut App) {
    services::refresh_models(cx);
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    match tab {
      DetailTab::Chat => Some(ChatPane::open(self, window, cx)),
      DetailTab::Api => Some(ApiPane::open(self, cx)),
      _ => None,
    }
  }

  fn all(cx: &App) -> Vec<Self> {
    docker_state(cx).read(cx).models.clone()
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).models_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_models(cx);
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Model { runner, name } => Some(id(*runner, name).into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |model| Selection::Model {
      runner: model.runner,
      name: model.name.clone(),
    });
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::ModelsUpdated | StateChanged::SelectionChanged | StateChanged::ViewChanged
    )
  }

  fn take_requested_tab(&self, cx: &mut App) -> Option<DetailTab> {
    services::take_requested_tab(&Resource::id(self), cx)
  }
}

/// `8.0B` as a number to sort by, in thousands.
fn parameter_count(label: &str) -> i64 {
  let split = label.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(label.len());
  let (number, unit) = label.split_at(split);
  let thousands = match unit {
    "M" => 1e3,
    "B" => 1e6,
    "T" => 1e9,
    _ => 1.,
  };
  #[allow(clippy::cast_possible_truncation, reason = "only compared")]
  let count = (number.parse::<f64>().unwrap_or(0.) * thousands) as i64;
  count
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parameters_sort_by_amount() {
    assert!(parameter_count("134.52M") < parameter_count("1.7B"));
    assert!(parameter_count("70B") < parameter_count("1T"));
    assert_eq!(parameter_count(""), 0);
  }

  #[test]
  fn contexts_are_short() {
    assert_eq!(tokens(8192), "8K");
    assert_eq!(tokens(512), "512");
  }
}
