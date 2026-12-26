use dockside_core::docker::{ERR_TRIVY_NOT_INSTALLED, ImageInfo, ScanSummary, trivy_install_hint};
use gpui_kit::component::{Icon, IconName, Sizable, button::Button, v_flex};
use gpui_kit::{App, Context, Render, SharedString, Subscription, Window, div, prelude::*};

use super::{copy_action, created_cell, pin_action};
use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, FavoriteRef, ImageScan, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::{Tone, render_install_hint, render_loading};
use crate::ui::destructive::Destructive;
use crate::ui::dialogs;
use crate::ui::resource::{
  Action, BulkAction, Cell, ColumnSpec, Create, Fact, Noun, Pane, Resource, RowTable, Section, delete_ticked, message,
  pane_toolbar,
};

/// Containers made from the image, running or not.
pub(crate) fn used_by(image: &ImageInfo, cx: &App) -> Vec<SharedString> {
  let mut names: Vec<SharedString> = docker_state(cx)
    .read(cx)
    .containers
    .iter()
    .filter(|container| container.image_id == image.id)
    .map(|container| container.name.clone().into())
    .collect();
  names.sort();
  names
}

/// Names people gave the image. Docker reports a placeholder when there are
/// none.
pub(crate) fn tags(image: &ImageInfo) -> impl Iterator<Item = &String> {
  image.repo_tags.iter().filter(|tag| *tag != "<none>:<none>")
}

fn reference(image: &ImageInfo) -> String {
  tags(image).next().unwrap_or(&image.id).clone()
}

fn summary(scan: &ScanSummary) -> (String, Tone) {
  let counts = [
    (scan.critical, "critical"),
    (scan.high, "high"),
    (scan.medium, "medium"),
    (scan.low, "low"),
  ];
  let worst: Vec<String> = counts
    .iter()
    .filter(|(count, _)| *count > 0)
    .take(2)
    .map(|(count, label)| format!("{count} {label}"))
    .collect();
  let tone = if scan.critical > 0 {
    Tone::Danger
  } else if scan.high > 0 {
    Tone::Warning
  } else {
    Tone::Success
  };
  if worst.is_empty() {
    ("None found".to_string(), tone)
  } else {
    (worst.join(", "), tone)
  }
}

impl Resource for ImageInfo {
  const NOUN: Noun = Noun {
    one: "image",
    many: "images",
  };
  const ICON: AppIcon = AppIcon::Image;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 280.),
    ColumnSpec::new("status", "Status", 100.),
    ColumnSpec::new("size", "Size", 100.).secondary(),
    ColumnSpec::new("vulnerabilities", "Vulnerabilities", 170.).secondary(),
    ColumnSpec::new("id", "ID", 130.).secondary(),
    ColumnSpec::new("created", "Age", 80.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Info, DetailTab::Layers, DetailTab::Vulnerabilities];
  const CREATE: Option<Create> = Some(Create {
    label: "Pull image…",
    open: dialogs::open_pull_image_dialog,
  });

  fn id(&self) -> SharedString {
    self.id.clone().into()
  }

  fn title(&self) -> SharedString {
    tags(self)
      .next()
      .cloned()
      .unwrap_or_else(|| format!("{} (untagged)", self.short_id()))
      .into()
  }

  fn cell(&self, column: &'static str, cx: &App) -> Cell {
    match column {
      "name" => {
        let others = tags(self).count().saturating_sub(1);
        if others == 0 {
          Cell::Name(self.title())
        } else {
          Cell::Name(format!("{} +{others}", self.title()).into())
        }
      }
      "status" => {
        let (label, tone) = if used_by(self, cx).is_empty() {
          ("Unused", Tone::Neutral)
        } else {
          ("In use", Tone::Success)
        };
        Cell::Status(label.into(), tone)
      }
      "size" => Cell::Ranked(self.display_size().into(), self.size),
      "vulnerabilities" => match docker_state(cx).read(cx).image_scans.get(&self.id) {
        None => Cell::text(""),
        Some(ImageScan::Running) => Cell::text("Scanning…"),
        Some(ImageScan::Failed(_)) => Cell::text("Scan failed"),
        Some(ImageScan::Done(scan)) => {
          let (label, tone) = summary(scan);
          Cell::Status(label.into(), tone)
        }
      },
      "id" => Cell::Code(self.short_id().to_string().into()),
      _ => created_cell(self.created),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    None
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    let details = docker_state(cx).read(cx).image_details.get(&self.id).cloned();
    let mut facts = vec![
      Fact::new("ID", self.short_id().to_string()),
      Fact::new("Size", self.display_size()),
      Fact::optional("Created", self.created.map(dockside_core::time::format_local)),
    ];
    let mut environment = Vec::new();
    if let Some(details) = details {
      let words = |command: Option<Vec<String>>| command.map(|words| words.join(" "));
      facts.extend([
        Fact::optional("Platform", details.platform),
        Fact::optional("Entry point", words(details.config_entrypoint)),
        Fact::optional("Command", words(details.config_cmd)),
        Fact::optional("Working directory", details.config_workdir),
        Fact::optional("Ports", Some(details.config_exposed_ports.join(", "))),
      ]);
      environment = details
        .config_env
        .into_iter()
        .map(|(name, value)| format!("{name}={value}").into())
        .collect();
    }
    vec![
      Section::Facts(facts),
      Section::List("Tags", tags(self).map(|tag| tag.clone().into()).collect()),
      Section::List("Used by", used_by(self, cx)),
      Section::List("Environment", environment),
      Section::labels(&self.labels),
    ]
  }

  fn actions(&self, cx: &App) -> Vec<Action> {
    let mut actions = vec![
      Action::new("Run…", IconName::Play, {
        let image = reference(self);
        move |window, cx| dialogs::open_create_container_dialog_for(&image, window, cx)
      })
      .prominent(),
      scan_action(self),
      Action::new("Tag…", AppIcon::Edit, {
        let image = reference(self);
        move |window, cx| dialogs::open_tag_image_dialog(image.clone(), window, cx)
      }),
    ];
    // Only something with a name can be pushed.
    if let Some((repository, tag)) = tags(self).next().and_then(|tag| tag.rsplit_once(':')) {
      let (repository, tag) = (repository.to_string(), tag.to_string());
      actions.push(Action::new("Push…", IconName::ArrowUp, move |window, cx| {
        dialogs::open_push_image_dialog(repository.clone(), tag.clone(), window, cx);
      }));
    }
    let (id, name) = (self.id.clone(), self.title().to_string());
    actions.extend([
      Action::new("Save to file…", IconName::ArrowDown, {
        let image = reference(self);
        move |window, cx| dialogs::prompt_save_image_tarball(image.clone(), window, cx)
      }),
      copy_action("Copy name", reference(self)),
      copy_action("Copy ID", self.id.clone()),
      pin_action(
        FavoriteRef::Image {
          id: self.id.clone(),
          repo_tag: self.title().to_string(),
        },
        cx,
      ),
      Action::new("Delete…", AppIcon::Trash, move |window, cx| {
        Destructive::DeleteImage {
          id: id.clone(),
          name: name.clone(),
        }
        .request(window, cx);
      })
      .destructive(),
    ]);
    actions
  }

  fn collection_actions() -> Vec<Action> {
    vec![
      Action::new(
        "Search Docker Hub…",
        AppIcon::Search,
        dialogs::open_registry_browser_dialog,
      ),
      Action::new("Build…", IconName::Frame, dialogs::open_build_image_dialog),
      Action::new("Load from file…", IconName::Inbox, dialogs::prompt_load_image_tarball),
      Action::new("Scan all", IconName::Eye, |_, cx| services::scan_all_images(cx)),
    ]
  }

  fn bulk_actions() -> Vec<BulkAction> {
    vec![
      BulkAction::new("Delete…", AppIcon::Trash, |ids, window, cx| {
        delete_ticked::<Self>(
          &ids,
          "Using them again means pulling or rebuilding them.",
          |image| {
            Some(Destructive::DeleteImage {
              id: image.id.clone(),
              name: image.display_name(),
            })
          },
          window,
          cx,
        );
      })
      .destructive(),
    ]
  }

  fn collection_note(cx: &App) -> Option<String> {
    let total: i64 = docker_state(cx).read(cx).images.iter().map(|image| image.size).sum();
    Some(bytesize::ByteSize(u64::try_from(total).ok()?).to_string())
  }

  fn opened(&self, cx: &mut App) {
    services::inspect_image(self.id.clone(), cx);
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    match tab {
      DetailTab::Layers => Some(LayersPane::open(self.id.clone(), window, cx)),
      DetailTab::Vulnerabilities => Some(ScanPane::open(self.clone(), window, cx)),
      _ => None,
    }
  }

  fn all(cx: &App) -> Vec<Self> {
    docker_state(cx).read(cx).images.clone()
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).images_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_images(cx);
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Image(image) => Some(image.id.clone().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |image| Selection::Image(image.clone()));
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::ImagesUpdated
        | StateChanged::ImageDetailsUpdated
        | StateChanged::ContainersUpdated
        | StateChanged::SelectionChanged
        | StateChanged::ViewChanged
    )
  }

  fn take_requested_tab(&self, _cx: &mut App) -> Option<DetailTab> {
    None
  }
}

fn scan_action(image: &ImageInfo) -> Action {
  let (id, reference) = (image.id.clone(), reference(image));
  Action::new("Scan for vulnerabilities", IconName::Eye, move |_, cx| {
    services::scan_image(id.clone(), reference.clone(), cx);
  })
}

struct LayersPane {
  image_id: String,
  table: RowTable,
  _state: Subscription,
}

impl LayersPane {
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("command", "Command", 240.),
    ColumnSpec::new("size", "Size", 100.),
    ColumnSpec::new("created", "Age", 80.),
  ];

  fn open(image_id: String, window: &mut Window, cx: &mut App) -> Pane {
    Pane::new(cx.new(|cx: &mut Context<'_, Self>| {
      let mut pane = Self {
        image_id,
        table: RowTable::new("Layers", Self::COLUMNS, window, cx),
        _state: cx.subscribe(&docker_state(cx), |this: &mut Self, _, event, cx| {
          if matches!(event, StateChanged::ImageDetailsUpdated) {
            this.reload(cx);
          }
        }),
      };
      pane.reload(cx);
      pane
    }))
  }

  fn reload(&mut self, cx: &mut Context<'_, Self>) {
    let rows = docker_state(cx)
      .read(cx)
      .image_details
      .get(&self.image_id)
      .iter()
      .flat_map(|details| &details.history)
      .map(|layer| {
        vec![
          Cell::Code(layer.short_command().into()),
          Cell::Ranked(layer.display_size().into(), layer.size),
          created_cell(layer.created),
        ]
      })
      .collect();
    self.table.set_rows(rows, cx);
    cx.notify();
  }
}

impl Render for LayersPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    if docker_state(cx).read(cx).image_details.contains_key(&self.image_id) {
      self.table.render().into_any_element()
    } else {
      render_loading("layers", cx).into_any_element()
    }
  }
}

struct ScanPane {
  image: ImageInfo,
  table: RowTable,
  _state: Subscription,
}

impl ScanPane {
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("package", "Package", 150.),
    ColumnSpec::new("severity", "Severity", 110.),
    ColumnSpec::new("id", "Advisory", 170.),
    ColumnSpec::new("installed", "Installed", 140.),
    ColumnSpec::new("fixed", "Fixed in", 140.),
    ColumnSpec::new("title", "Title", 320.),
  ];

  fn open(image: ImageInfo, window: &mut Window, cx: &mut App) -> Pane {
    Pane::new(cx.new(|cx: &mut Context<'_, Self>| {
      let mut pane = Self {
        image,
        table: RowTable::new("Vulnerabilities", Self::COLUMNS, window, cx),
        _state: cx.subscribe(&docker_state(cx), |this: &mut Self, _, event, cx| {
          if matches!(event, StateChanged::ImageDetailsUpdated) {
            this.reload(cx);
          }
        }),
      };
      pane.reload(cx);
      pane
    }))
  }

  fn reload(&mut self, cx: &mut Context<'_, Self>) {
    let rows = match docker_state(cx).read(cx).image_scans.get(&self.image.id) {
      Some(ImageScan::Done(scan)) => scan
        .vulns
        .iter()
        .map(|found| {
          let (rank, label, tone) = severity(&found.severity);
          vec![
            Cell::Name(found.package.clone().into()),
            Cell::RankedStatus(label.into(), tone, rank),
            match &found.primary_url {
              Some(url) => Cell::Link(found.id.clone().into(), url.clone().into()),
              None => Cell::Code(found.id.clone().into()),
            },
            Cell::Code(found.installed_version.clone().into()),
            Cell::Code(found.fixed_version.clone().unwrap_or_default().into()),
            Cell::text(found.title.clone()),
          ]
        })
        .collect(),
      _ => Vec::new(),
    };
    self.table.set_rows(rows, cx);
    cx.notify();
  }

  fn scan_button(&self, label: &'static str) -> Button {
    let action = scan_action(&self.image);
    Button::new("scan")
      .label(label)
      .outline()
      .small()
      .on_click(move |_, window, cx| action.run(window, cx))
  }
}

/// Rank, for sorting, with the worst highest.
fn severity(name: &str) -> (i64, &'static str, Tone) {
  match name {
    "CRITICAL" => (4, "Critical", Tone::Danger),
    "HIGH" => (3, "High", Tone::Warning),
    "MEDIUM" => (2, "Medium", Tone::Info),
    "LOW" => (1, "Low", Tone::Neutral),
    _ => (0, "Unknown", Tone::Neutral),
  }
}

impl Render for ScanPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let scan = docker_state(cx).read(cx).image_scans.get(&self.image.id).cloned();
    match scan {
      None => message(
        Icon::new(IconName::Eye),
        "Not scanned yet",
        "Trivy checks the packages in this image for known vulnerabilities.",
        cx,
      )
      .child(self.scan_button("Scan now")),
      Some(ImageScan::Running) => render_loading("vulnerabilities", cx),
      Some(ImageScan::Failed(error)) if error == ERR_TRIVY_NOT_INSTALLED => v_flex()
        .size_full()
        .p_4()
        .gap_3()
        .items_start()
        .child(render_install_hint(&trivy_install_hint(), cx))
        .child(self.scan_button("Try again")),
      Some(ImageScan::Failed(error)) => {
        message(IconName::CircleX, "The scan failed", error, cx).child(self.scan_button("Try again"))
      }
      Some(ImageScan::Done(scan)) if scan.vulns.is_empty() => message(
        IconName::Check,
        "No known vulnerabilities",
        "Trivy found nothing in this image.",
        cx,
      )
      .child(self.scan_button("Scan again")),
      Some(ImageScan::Done(scan)) => v_flex()
        .size_full()
        .child(
          pane_toolbar(cx)
            .child(
              div()
                .flex_1()
                .text_sm()
                .child(format!("{} found: {}", scan.vulns.len(), summary(&scan).0)),
            )
            .child(self.scan_button("Scan again")),
        )
        .child(div().flex_1().min_h_0().child(self.table.render())),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_scan_is_summed_up_by_its_worst_findings() {
    let mut scan = ScanSummary::default();
    assert_eq!(summary(&scan), ("None found".to_string(), Tone::Success));
    scan.low = 9;
    scan.medium = 3;
    scan.high = 2;
    assert_eq!(summary(&scan), ("2 high, 3 medium".to_string(), Tone::Warning));
    scan.critical = 1;
    assert_eq!(summary(&scan), ("1 critical, 2 high".to_string(), Tone::Danger));
  }
}
