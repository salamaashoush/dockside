//! What nothing uses any more, and could be deleted to free disk space.

use dockside_core::docker::{ContainerInfo, ContainerState, ImageInfo, NetworkInfo, VolumeInfo, format_bytes};
use dockside_core::kubernetes::{K8sKind, PodInfo, PodPhase};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, v_flex};
use gpui_kit::{AnyElement, App, Div, FontWeight, SharedString, Window, div, prelude::*, rems};

use super::docker::containers::container_status;
use super::docker::{created_cell, images, volumes};
use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, LoadState, Selection, StateChanged, docker_state, settings_state};
use crate::ui::components::Tone;
use crate::ui::destructive::Destructive;
use crate::ui::resource::{
  Action, BulkAction, Cell, ColumnSpec, Noun, Pane, Resource, Section, delete_ticked, stat_cards,
};

/// Something nothing uses. Its details are those of its own page.
#[derive(Clone)]
pub enum Leftover {
  Container(ContainerInfo),
  Image(ImageInfo),
  Volume(VolumeInfo),
  Network(NetworkInfo),
  Pod(PodInfo),
  /// How many bytes no build uses.
  BuildCache(i64),
}

/// Call the same thing on whatever this is, or `$otherwise` for the cache.
macro_rules! delegate {
  ($self:ident, $item:ident => $call:expr, $otherwise:expr) => {
    match $self {
      Leftover::Container($item) => $call,
      Leftover::Image($item) => $call,
      Leftover::Volume($item) => $call,
      Leftover::Network($item) => $call,
      Leftover::Pod($item) => $call,
      Leftover::BuildCache(_) => $otherwise,
    }
  };
}

fn is_unnamed(volume: &VolumeInfo) -> bool {
  volumes::is_anonymous(&volume.name)
}

fn has_ended(pod: &PodInfo) -> bool {
  let is_clusters_own = matches!(
    pod.namespace.as_str(),
    "kube-system" | "kube-public" | "kube-node-lease"
  );
  matches!(pod.phase, PodPhase::Succeeded | PodPhase::Failed) && !is_clusters_own
}

/// The same name can belong to a volume and a network.
fn id_of(kind: &str, id: &str) -> SharedString {
  format!("{kind}:{id}").into()
}

impl Leftover {
  fn kind(&self) -> &'static str {
    match self {
      Self::Container(_) => "Container",
      Self::Image(_) => "Image",
      Self::Volume(_) => "Volume",
      Self::Network(_) => "Network",
      Self::Pod(_) => "Pod",
      Self::BuildCache(_) => "Build cache",
    }
  }

  fn reason(&self) -> (SharedString, Tone) {
    match self {
      Self::Container(container) => container_status(container),
      Self::Image(image) if images::tags(image).next().is_none() => ("Has no tag".into(), Tone::Neutral),
      Self::Image(_) => ("No container uses it".into(), Tone::Neutral),
      Self::Volume(volume) if is_unnamed(volume) => ("Unused, was never named".into(), Tone::Neutral),
      Self::Volume(_) => ("Unused, but has a name".into(), Tone::Warning),
      Self::Network(_) => ("No container is attached".into(), Tone::Neutral),
      Self::Pod(pod) => (pod.status.clone().into(), Tone::Neutral),
      Self::BuildCache(_) => ("Left from earlier builds".into(), Tone::Neutral),
    }
  }

  fn size(&self) -> Option<i64> {
    match self {
      Self::Container(container) => container.size_rw,
      Self::Image(image) => Some(image.size),
      Self::Volume(volume) => volume.usage_data.as_ref().map(|usage| usage.size),
      Self::BuildCache(size) => Some(*size),
      Self::Network(_) | Self::Pod(_) => None,
    }
  }

  fn delete(&self) -> Destructive {
    match self {
      Self::Container(container) => Destructive::DeleteStoppedContainer {
        id: container.id.clone(),
        name: container.name.clone(),
      },
      Self::Image(image) => Destructive::DeleteImage {
        id: image.id.clone(),
        name: image.display_name(),
      },
      Self::Volume(volume) => Destructive::DeleteVolume {
        name: volume.name.clone(),
      },
      Self::Network(network) => Destructive::DeleteNetwork {
        id: network.id.clone(),
        name: network.name.clone(),
      },
      Self::Pod(pod) => Destructive::DeleteK8s {
        kind: K8sKind::Pod,
        name: pod.name.clone(),
        namespace: pod.namespace.clone(),
      },
      Self::BuildCache(_) => Destructive::ClearBuildCache,
    }
  }
}

/// The worst that comes from deleting these.
fn consequence(items: &[Leftover]) -> String {
  let volumes = || {
    items.iter().filter_map(|item| match item {
      Leftover::Volume(volume) => Some(volume),
      _ => None,
    })
  };
  let named: Vec<&str> = volumes()
    .filter(|volume| !is_unnamed(volume))
    .map(|volume| volume.name.as_str())
    .collect();
  if !named.is_empty() {
    return format!("All data in {} is permanently lost.", named.join(", "));
  }
  if volumes().next().is_some() {
    return "All data in the volumes is permanently lost.".into();
  }
  let has = |kind: fn(&Leftover) -> bool| items.iter().any(kind);
  if has(|item| matches!(item, Leftover::Container(_))) {
    return "Files written inside the containers are lost.".into();
  }
  if has(|item| matches!(item, Leftover::Image(_))) {
    return "Using the images again means pulling or building them again.".into();
  }
  "This can't be undone.".into()
}

impl Resource for Leftover {
  const NOUN: Noun = Noun {
    one: "item",
    many: "items",
  };
  const ICON: AppIcon = AppIcon::Trash;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 320.),
    ColumnSpec::new("size", "Size", 100.),
    ColumnSpec::new("kind", "Kind", 110.).secondary(),
    ColumnSpec::new("reason", "Why it is here", 220.).secondary(),
    ColumnSpec::new("created", "Age", 80.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Info];

  fn id(&self) -> SharedString {
    delegate!(self, item => id_of(self.kind(), &Resource::id(item)), "build-cache".into())
  }

  fn tabs(&self) -> &'static [DetailTab] {
    delegate!(self, item => Resource::tabs(item), Self::TABS)
  }

  fn title(&self) -> SharedString {
    delegate!(self, item => Resource::title(item), "Build cache".into())
  }

  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    match column {
      "name" => Cell::Name(match self {
        Self::Volume(volume) if is_unnamed(volume) => format!("{}…", &volume.name[..12]).into(),
        _ => self.title(),
      }),
      "size" => match self.size() {
        Some(size) => Cell::Ranked(format_bytes(u64::try_from(size).unwrap_or(0)).into(), size),
        None => Cell::Ranked(SharedString::default(), -1),
      },
      "kind" => Cell::text(self.kind()),
      "reason" => {
        let (reason, tone) = self.reason();
        Cell::Status(reason, tone)
      }
      _ => match self {
        Self::Container(container) => created_cell(container.created),
        Self::Image(image) => created_cell(image.created),
        Self::Volume(volume) => created_cell(volume.created),
        Self::Network(network) => created_cell(network.created),
        Self::Pod(pod) => Cell::Ranked(pod.age.to_string().into(), pod.age.seconds()),
        Self::BuildCache(_) => Cell::Ranked(SharedString::default(), -1),
      },
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    delegate!(self, item => Resource::status(item), None)
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    delegate!(self, item => Resource::sections(item, cx), Vec::new())
  }

  fn actions(&self, cx: &App) -> Vec<Action> {
    let clear = || {
      vec![
        Action::new("Clear…", AppIcon::Trash, |window, cx| {
          Destructive::ClearBuildCache.request(window, cx);
        })
        .destructive(),
      ]
    };
    delegate!(self, item => Resource::actions(item, cx), clear())
  }

  fn bulk_actions() -> Vec<BulkAction> {
    vec![
      BulkAction::new("Delete…", AppIcon::Trash, |ids, window, cx| {
        let is_ticked = |item: &Self| ids.iter().any(|id| *id == *item.id());
        let ticked: Vec<Self> = Self::all(cx).into_iter().filter(is_ticked).collect();
        let delete = |item: &Self| Some(item.delete());
        delete_ticked(&ids, consequence(&ticked), delete, window, cx);
      })
      .destructive(),
    ]
  }

  fn opened(&self, cx: &mut App) {
    delegate!(self, item => Resource::opened(item, cx), ());
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    delegate!(self, item => Resource::pane(item, tab, window, cx), None)
  }

  /// What frees the most first.
  fn all(cx: &App) -> Vec<Self> {
    let state = docker_state(cx).read(cx);
    let has_stopped = |container: &&ContainerInfo| {
      let is_stopped = matches!(
        container.state,
        ContainerState::Created | ContainerState::Exited | ContainerState::Dead
      );
      is_stopped && !container.is_kubernetes()
    };
    let is_attached = |network: &NetworkInfo| {
      let mut containers = state.containers.iter();
      containers.any(|container| container.networks_used.contains(&network.name))
    };
    let mut all: Vec<Self> = Vec::new();
    // Until the containers are known, everything looks unused.
    if matches!(state.containers_state, LoadState::Loaded) {
      let containers = state.containers.iter().filter(has_stopped);
      all.extend(containers.cloned().map(Self::Container));
      let images = state
        .images
        .iter()
        .filter(|image| images::used_by(image, cx).is_empty());
      all.extend(images.cloned().map(Self::Image));
      let volumes = state
        .volumes
        .iter()
        .filter(|volume| volumes::used_by(volume, cx).is_empty());
      all.extend(volumes.cloned().map(Self::Volume));
      let networks = state.networks.iter();
      let networks = networks.filter(|network| !network.is_system_network() && !is_attached(network));
      all.extend(networks.cloned().map(Self::Network));
    }
    if settings_state(cx).read(cx).settings.kubernetes_enabled {
      all.extend(state.pods.iter().filter(|pod| has_ended(pod)).cloned().map(Self::Pod));
    }
    let cache = state.disk_usage.as_ref().map(|usage| usage.build_cache_reclaimable);
    all.extend(cache.filter(|size| *size > 0).map(Self::BuildCache));
    all.sort_by_key(|item| std::cmp::Reverse(item.size()));
    all
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).containers_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_containers(cx);
    services::refresh_images(cx);
    services::refresh_volumes(cx);
    services::refresh_networks(cx);
    services::refresh_disk_usage(cx);
    if settings_state(cx).read(cx).settings.kubernetes_enabled {
      services::refresh_kind(K8sKind::Pod, cx);
    }
  }

  fn render_empty(cx: &App) -> Option<AnyElement> {
    let muted = cx.theme().muted_foreground;
    Some(
      v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .child(Icon::new(Self::ICON).large().text_color(muted))
        .child(div().font_weight(FontWeight::SEMIBOLD).child("Nothing to clean up"))
        .child(
          div()
            .text_sm()
            .text_color(muted)
            .child("Every image, volume and network is in use."),
        )
        .into_any_element(),
    )
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    let container = <ContainerInfo as Resource>::selected_id(cx).map(|id| id_of("Container", &id));
    container
      .or_else(|| <ImageInfo as Resource>::selected_id(cx).map(|id| id_of("Image", &id)))
      .or_else(|| <VolumeInfo as Resource>::selected_id(cx).map(|id| id_of("Volume", &id)))
      .or_else(|| <NetworkInfo as Resource>::selected_id(cx).map(|id| id_of("Network", &id)))
      .or_else(|| <PodInfo as Resource>::selected_id(cx).map(|id| id_of("Pod", &id)))
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    match selected {
      Some(leftover) => {
        delegate!(leftover, item => Resource::select(Some(item), cx), services::set_selection(Selection::None, cx));
      }
      None => services::set_selection(Selection::None, cx),
    }
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(event, StateChanged::ContainerDetailsUpdated)
      || <ContainerInfo as Resource>::is_affected_by(event)
      || <ImageInfo as Resource>::is_affected_by(event)
      || <VolumeInfo as Resource>::is_affected_by(event)
      || <NetworkInfo as Resource>::is_affected_by(event)
      || <PodInfo as Resource>::is_affected_by(event)
  }

  fn take_requested_tab(&self, cx: &mut App) -> Option<DetailTab> {
    delegate!(self, item => Resource::take_requested_tab(item, cx), None)
  }
}

/// How much of the disk one kind takes, and how much of that is for nothing.
fn disk_card(title: &'static str, used: i64, free: i64, cx: &App) -> Div {
  let theme = cx.theme();
  let bytes = |size: i64| format_bytes(u64::try_from(size).unwrap_or(0));
  #[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "drawn as a bar"
  )]
  let share = if used > 0 {
    (free as f64 / used as f64 * 100.) as f32
  } else {
    0.
  };
  v_flex()
    .flex_1()
    .min_w(rems(12.))
    .p_3()
    .gap_1()
    .border_1()
    .border_color(theme.border)
    .rounded(theme.radius)
    .child(div().text_sm().text_color(theme.muted_foreground).child(title))
    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(bytes(used)))
    .child(
      div()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(format!("{} of it unused", bytes(free))),
    )
    .child(
      Progress::new(title)
        .mt_2()
        .xsmall()
        .color(theme.warning)
        .value(share)
        .accessibility_label(format!("Unused share of {title}")),
    )
}

pub fn above(cx: &App) -> AnyElement {
  let usage = docker_state(cx).read(cx).disk_usage.clone().unwrap_or_default();
  div()
    .p_4()
    .border_b_1()
    .border_color(cx.theme().border)
    .child(
      stat_cards()
        .child(disk_card("Images", usage.images_size, usage.images_reclaimable, cx))
        .child(disk_card(
          "Containers",
          usage.containers_size,
          usage.containers_reclaimable,
          cx,
        ))
        .child(disk_card("Volumes", usage.volumes_size, usage.volumes_reclaimable, cx))
        .child(disk_card(
          "Build cache",
          usage.build_cache_size,
          usage.build_cache_reclaimable,
          cx,
        )),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn volume(name: &str) -> Leftover {
    Leftover::Volume(VolumeInfo {
      name: name.into(),
      driver: "local".into(),
      mountpoint: String::new(),
      created: None,
      labels: std::collections::HashMap::new(),
      scope: "local".into(),
      status: None,
      usage_data: None,
    })
  }

  #[test]
  fn volumes_somebody_named_are_named_in_the_warning() {
    let unnamed = volume(&"a".repeat(64));
    let cache = Leftover::BuildCache(1);
    assert!(!consequence(std::slice::from_ref(&cache)).contains("mages"));
    assert!(consequence(&[cache, unnamed.clone()]).contains("the volumes"));
    assert!(consequence(&[unnamed, volume("orders")]).contains("orders"));
  }
}
