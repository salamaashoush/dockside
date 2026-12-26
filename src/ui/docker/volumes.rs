use dockside_core::docker::VolumeInfo;
use dockside_core::files::FileEntry;
use gpui_kit::component::IconName;
use gpui_kit::{App, SharedString, Task, Window};

use super::{copy_action, created_cell, pin_action};
use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, FavoriteRef, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::Tone;
use crate::ui::destructive::Destructive;
use crate::ui::resource::{
  Action, BulkAction, Cell, ColumnSpec, Create, Fact, FileSource, FilesPane, Noun, Pane, Resource, Section,
  delete_ticked,
};

/// Containers that mount the volume, running or not.
pub(crate) fn used_by(volume: &VolumeInfo, cx: &App) -> Vec<SharedString> {
  let mut names: Vec<SharedString> = docker_state(cx)
    .read(cx)
    .containers
    .iter()
    .filter(|container| container.volumes_used.contains(&volume.name))
    .map(|container| container.name.clone().into())
    .collect();
  names.sort();
  names
}

/// Docker names volumes nobody named with 64 hexadecimal digits.
pub(crate) fn is_anonymous(name: &str) -> bool {
  name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The name, or what stands for it when it is only digits.
pub(super) fn short_name(name: &str) -> String {
  if is_anonymous(name) {
    format!("{} (anonymous)", &name[..12])
  } else {
    name.to_string()
  }
}

impl Resource for VolumeInfo {
  const NOUN: Noun = Noun {
    one: "volume",
    many: "volumes",
  };
  const ICON: AppIcon = AppIcon::Volume;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 280.),
    ColumnSpec::new("status", "Status", 100.),
    ColumnSpec::new("used_by", "Used by", 200.).secondary(),
    ColumnSpec::new("size", "Size", 100.).secondary(),
    ColumnSpec::new("driver", "Driver", 90.).secondary(),
    ColumnSpec::new("created", "Age", 80.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Info, DetailTab::Files];
  const CREATE: Option<Create> = Some(Create {
    label: "Create volume…",
    open: super::create::open_volume,
  });

  fn id(&self) -> SharedString {
    self.name.clone().into()
  }

  fn title(&self) -> SharedString {
    self.name.clone().into()
  }

  fn cell(&self, column: &'static str, cx: &App) -> Cell {
    match column {
      "name" => Cell::Name(short_name(&self.name).into()),
      "status" => {
        // The engine's own count includes the container that reads files here.
        let (label, tone) = if used_by(self, cx).is_empty() {
          ("Unused", Tone::Neutral)
        } else {
          ("In use", Tone::Success)
        };
        Cell::Status(label.into(), tone)
      }
      "used_by" => Cell::text(used_by(self, cx).join(", ")),
      "size" => match &self.usage_data {
        Some(usage) => Cell::Ranked(self.display_size().into(), usage.size),
        None => Cell::Ranked(SharedString::default(), -1),
      },
      "driver" => Cell::text(self.driver.clone()),
      _ => created_cell(self.created),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    None
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    vec![
      Section::Facts(vec![
        Fact::new("Name", self.name.clone()),
        Fact::optional("Size", self.usage_data.as_ref().map(|_| self.display_size())),
        Fact::optional("Created", self.created.map(dockside_core::time::format_local)),
        Fact::new("Driver", self.driver.clone()),
        Fact::new("Scope", self.scope.to_lowercase()),
        Fact::new("Mount point", self.mountpoint.clone()),
      ]),
      Section::Items(
        "Used by",
        super::container_items(cx, |container| container.volumes_used.contains(&self.name)),
      ),
      Section::labels(&self.labels),
    ]
  }

  fn actions(&self, cx: &App) -> Vec<Action> {
    let name = || self.name.clone();
    vec![
      Action::new("Back up…", IconName::ArrowDown, {
        let name = name();
        move |window, cx| super::volume_dialogs::prompt_backup_volume(name.clone(), window, cx)
      })
      .prominent(),
      Action::new("Restore…", IconName::ArrowUp, {
        let name = name();
        move |window, cx| super::volume_dialogs::prompt_restore_volume(name.clone(), window, cx)
      }),
      Action::new("Clone…", IconName::Plus, {
        let name = name();
        move |window, cx| super::volume_dialogs::prompt_clone_volume(name.clone(), window, cx)
      }),
      copy_action("Copy name", name()),
      pin_action(FavoriteRef::Volume { name: name() }, cx),
      Action::new("Delete…", AppIcon::Trash, {
        let name = name();
        move |window, cx| Destructive::DeleteVolume { name: name.clone() }.request(window, cx)
      })
      .destructive(),
    ]
  }

  fn bulk_actions() -> Vec<BulkAction> {
    vec![
      BulkAction::new("Delete…", AppIcon::Trash, |ids, window, cx| {
        delete_ticked::<Self>(
          &ids,
          "All data in them is permanently lost.",
          |volume| {
            Some(Destructive::DeleteVolume {
              name: volume.name.clone(),
            })
          },
          window,
          cx,
        );
      })
      .destructive(),
    ]
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    (tab == DetailTab::Files).then(|| FilesPane::open(VolumeFiles(self.name.clone()), window, cx))
  }

  fn all(cx: &App) -> Vec<Self> {
    docker_state(cx).read(cx).volumes.clone()
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).volumes_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_volumes(cx);
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Volume(name) => Some(name.clone().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |volume| Selection::Volume(volume.name.clone()));
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::VolumesUpdated
        | StateChanged::ContainersUpdated
        | StateChanged::SelectionChanged
        | StateChanged::ViewChanged
    )
  }
}

struct VolumeFiles(String);

impl FileSource for VolumeFiles {
  fn list(&self, path: String, cx: &mut App) -> Task<anyhow::Result<Vec<FileEntry>>> {
    let volume = self.0.clone();
    services::ask_docker(cx, move |docker| async move {
      docker.list_volume_files(&volume, &path).await
    })
  }

  fn read(&self, path: String, cx: &mut App) -> Task<anyhow::Result<String>> {
    let volume = self.0.clone();
    services::ask_docker(cx, move |docker| async move {
      docker.read_volume_file(&volume, &path).await
    })
  }

  fn resolve(&self, path: String, cx: &mut App) -> Task<anyhow::Result<(String, bool)>> {
    let volume = self.0.clone();
    services::ask_docker(cx, move |docker| async move {
      let target = docker.resolve_volume_symlink(&volume, &path).await?;
      let is_dir = docker.is_volume_directory(&volume, &target).await?;
      Ok((target, is_dir))
    })
  }

  fn close(&self, cx: &mut App) {
    let volume = self.0.clone();
    services::ask_docker(
      cx,
      move |docker| async move { docker.close_volume_files(&volume).await },
    )
    .detach();
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_generated_names_are_anonymous() {
    assert!(is_anonymous(&"0a".repeat(32)));
    assert!(!is_anonymous("shop_db-data"));
    assert!(!is_anonymous(&"g".repeat(64)));
  }
}
