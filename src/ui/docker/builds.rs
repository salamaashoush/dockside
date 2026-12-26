//! Builds and how they went.

use std::path::Path;
use std::time::Duration;

use dockside_core::docker::{BuildDetails, BuildRecord, BuildStatus, BuildStep};
use dockside_core::kubernetes::Age;
use dockside_core::time::{format_local, format_seconds};
use gpui_kit::component::{Icon, IconName};
use gpui_kit::{AnyElement, App, IntoElement, SharedString, Window};

use super::copy_action;
use super::image_forms::{BuildForm, open_build, open_build_again};
use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::Tone;
use crate::ui::destructive::Destructive;
use crate::ui::resource::{
  Action, BulkAction, Cell, ColumnSpec, Create, Fact, Item, Noun, Pane, Resource, Section, TextPane, delete_ticked,
  message,
};

fn status(status: BuildStatus) -> (SharedString, Tone) {
  match status {
    BuildStatus::Running => ("Running".into(), Tone::Info),
    BuildStatus::Done => ("Built".into(), Tone::Success),
    BuildStatus::Failed => ("Failed".into(), Tone::Danger),
    BuildStatus::Canceled => ("Canceled".into(), Tone::Neutral),
  }
}

/// Without the digest that follows a base image.
fn step_title(name: &str) -> String {
  let words = name
    .split(' ')
    .map(|word| word.split("@sha256:").next().unwrap_or(word));
  words.collect::<Vec<_>>().join(" ")
}

fn step_item(step: &BuildStep) -> Item {
  let tone = match (&step.error, step.is_cached, step.seconds) {
    (Some(_), ..) => Tone::Danger,
    (None, false, Some(_)) => Tone::Success,
    _ => Tone::Neutral,
  };
  let item = Item::of_tone(tone, step_title(&step.name)).more(step.output.clone(), step.error.is_some());
  match step.seconds {
    _ if step.is_cached => item.badge("Cached", Tone::Neutral),
    Some(seconds) => item.badge(format_seconds(seconds), tone),
    None => item.badge("Skipped", Tone::Neutral),
  }
}

fn detail_sections(details: &BuildDetails, cx: &App) -> Vec<Section> {
  let mut sections = Vec::new();
  if let Some(error) = &details.error {
    let failure = Item::of_tone(Tone::Danger, error.clone()).more(details.error_source.clone(), true);
    sections.push(Section::Items("What went wrong", vec![failure]));
  }
  sections.push(Section::Facts(vec![
    Fact::optional("From", Some(details.context.clone())),
    Fact::optional("Dockerfile", Some(details.dockerfile.clone())),
    Fact::optional("Stage", details.target.clone()),
    Fact::optional("Platforms", Some(details.platforms.join(", "))),
  ]));
  let images = docker_state(cx).read(cx).images.iter();
  let made = images.filter(|image| details.digests.contains(&image.id)).map(|image| {
    let id = image.id.clone();
    Item::new(AppIcon::Image, image.display_name()).opens(move |cx| services::open_image(&id, cx))
  });
  sections.push(Section::Items("Made", made.collect()));
  let (internal, steps): (Vec<_>, Vec<_>) = details.steps.iter().partition(|step| step.is_internal());
  sections.push(Section::Items("Steps", steps.into_iter().map(step_item).collect()));
  let bases = details.base_images.iter();
  sections.push(Section::Items(
    "Based on",
    bases.map(|image| Item::new(AppIcon::Image, image.clone())).collect(),
  ));
  let arguments = details.arguments.iter().map(|(name, value)| (name, value));
  sections.push(Section::pairs("Build arguments", arguments));
  sections.push(Section::Items(
    "Preparation",
    internal.into_iter().map(step_item).collect(),
  ));
  sections
}

/// The form for the same build, if its folder is on this computer still.
fn same_build(build: &BuildRecord, cx: &App) -> Option<BuildForm> {
  let state = docker_state(cx).read(cx);
  let details = state.build_details.get(&build.id)?.as_ref().ok()?;
  let context = Path::new(&details.context);
  if !context.is_absolute() || !context.is_dir() {
    return None;
  }
  let mut images = state.images.iter().filter(|image| details.digests.contains(&image.id));
  let tag = images.find_map(|image| image.repo_tags.first().cloned());
  Some(BuildForm {
    context: details.context.clone(),
    dockerfile: details.dockerfile.clone(),
    target: details.target.clone().unwrap_or_default(),
    tag: tag.unwrap_or_default(),
    platform: details.platforms.join(","),
    arguments: details.arguments.clone(),
  })
}

impl Resource for BuildRecord {
  const NOUN: Noun = Noun {
    one: "build",
    many: "builds",
  };
  const ICON: AppIcon = AppIcon::Activity;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 260.),
    ColumnSpec::new("status", "Status", 120.),
    ColumnSpec::new("took", "Took", 100.).secondary(),
    ColumnSpec::new("steps", "Steps", 90.).secondary(),
    ColumnSpec::new("cached", "Cached", 90.).secondary(),
    ColumnSpec::new("age", "Age", 80.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Info, DetailTab::Logs];
  const CREATE: Option<Create> = Some(Create {
    label: "Build image…",
    open: open_build,
  });

  fn id(&self) -> SharedString {
    self.id.clone().into()
  }

  fn title(&self) -> SharedString {
    // Names are kept on the computer that built, which may be another.
    if self.name.is_empty() {
      let id: String = self.id.chars().take(8).collect();
      return format!("Unnamed {id}").into();
    }
    self.name.clone().into()
  }

  #[allow(clippy::cast_possible_truncation, reason = "only orders rows")]
  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    match column {
      "name" => Cell::Name(self.title()),
      "status" => {
        let (label, tone) = status(self.status);
        Cell::Status(label, tone)
      }
      "took" => match self.seconds() {
        Some(seconds) => Cell::Ranked(format_seconds(seconds).into(), (seconds * 1000.) as i64),
        None => Cell::Ranked("".into(), -1),
      },
      "steps" => Cell::Ranked(self.steps.to_string().into(), self.steps.into()),
      "cached" => Cell::Ranked(self.cached.to_string().into(), self.cached.into()),
      _ => {
        let age = Age::since_unix(self.started.map(jiff::Timestamp::as_second));
        Cell::Ranked(age.to_string().into(), age.seconds())
      }
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    Some(status(self.status))
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    let took = self.seconds().map_or_else(|| "–".to_string(), format_seconds);
    let started = self.started.map(format_local);
    let mut sections = vec![Section::Tiles(
      "",
      vec![
        ("Took", took.into(), Tone::Neutral),
        ("Steps", self.steps.to_string().into(), Tone::Neutral),
        ("Cached", self.cached.to_string().into(), Tone::Neutral),
      ],
    )];
    match docker_state(cx).read(cx).build_details.get(&self.id) {
      Some(Ok(details)) => sections.extend(detail_sections(details, cx)),
      Some(Err(why)) => sections.push(Section::Items(
        "Details",
        vec![Item::of_tone(Tone::Danger, "They couldn't be read").more(why.clone(), true)],
      )),
      None => {}
    }
    sections.push(Section::Facts(vec![
      Fact::optional("Started", started),
      Fact::new("ID", self.id.clone()),
    ]));
    sections
  }

  fn actions(&self, cx: &App) -> Vec<Action> {
    let mut actions = Vec::new();
    if same_build(self, cx).is_some() {
      let build = self.clone();
      actions.push(
        Action::new("Build again…", AppIcon::Restart, move |window, cx| {
          if let Some(form) = same_build(&build, cx) {
            open_build_again(form, window, cx);
          }
        })
        .prominent(),
      );
    }
    actions.push(copy_action("Copy ID", self.id.clone()));
    let (id, name) = (self.id.clone(), self.title().to_string());
    actions.push(
      Action::new("Delete record…", AppIcon::Trash, move |window, cx| {
        Destructive::DeleteBuild {
          id: id.clone(),
          name: name.clone(),
        }
        .request(window, cx);
      })
      .destructive(),
    );
    actions
  }

  fn bulk_actions() -> Vec<BulkAction> {
    vec![
      BulkAction::new("Delete…", AppIcon::Trash, |ids, window, cx| {
        let delete = |build: &Self| {
          Some(Destructive::DeleteBuild {
            id: build.id.clone(),
            name: build.title().to_string(),
          })
        };
        delete_ticked(
          &ids,
          "Only the records go. The images they made stay.",
          delete,
          window,
          cx,
        );
      })
      .destructive(),
    ]
  }

  fn opened(&self, cx: &mut App) {
    services::inspect_build(self.id.clone(), cx);
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    let id = self.id.clone();
    (tab == DetailTab::Logs).then(|| TextPane::open("text", move |cx| services::build_log(id.clone(), cx), window, cx))
  }

  fn all(cx: &App) -> Vec<Self> {
    docker_state(cx).read(cx).builds.clone()
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).builds_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_builds(cx);
  }

  // The engine tells nobody about builds.
  fn poll(cx: &mut App) {
    services::refresh_builds(cx);
  }

  fn poll_interval(_: &App) -> Duration {
    Duration::from_secs(5)
  }

  fn render_empty(cx: &App) -> Option<AnyElement> {
    let hint = "Images you build show up here, whether with Dockside or docker build.";
    Some(message(Icon::new(IconName::Inbox), "No builds yet", hint, cx).into_any_element())
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Build(id) => Some(id.clone().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |build| Selection::Build(build.id.clone()));
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::BuildsUpdated
        | StateChanged::ImagesUpdated
        | StateChanged::SelectionChanged
        | StateChanged::ViewChanged
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn digests_stay_out_of_titles() {
    assert_eq!(
      step_title("[1/2] FROM docker.io/library/busybox:stable@sha256:73aaf0"),
      "[1/2] FROM docker.io/library/busybox:stable"
    );
    assert_eq!(step_title("[2/2] RUN echo a  b"), "[2/2] RUN echo a  b");
  }
}
