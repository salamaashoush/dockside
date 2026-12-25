use gpui_kit::component::{
  Icon, IconName, IndexPath, Sizable,
  button::{Button, ButtonVariants},
  input::{Input, InputState},
  list::{List, ListDelegate, ListEvent, ListItem, ListState},
  menu::{DropdownMenu, PopupMenuItem},
};
use gpui_kit::{App, Context, Entity, Render, SharedString, Styled, Window, div, prelude::*, px};

use crate::assets::AppIcon;
use crate::services;
use crate::state::{DockerState, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::{
  PageHeader, ResourceRow, Tone, empty_state, icon_tile, meta_chip, meta_line, render_error, render_loading,
  search_bar, section_label, status_badge, toolbar_button,
};
use crate::ui::destructive::Destructive;
use dockside_core::docker::VolumeInfo;

/// Docker names anonymous volumes with a random 64-character hex id.
fn is_anonymous(name: &str) -> bool {
  name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Volume list events emitted to parent
pub enum VolumeListEvent {
  Selected(Box<VolumeInfo>),
}

/// Delegate for the volume list
pub struct VolumeListDelegate {
  docker_state: Entity<DockerState>,
  search_query: String,
}

impl VolumeListDelegate {
  fn volumes<'a>(&self, cx: &'a App) -> &'a Vec<VolumeInfo> {
    &self.docker_state.read(cx).volumes
  }

  fn filtered_volumes(&self, cx: &App) -> Vec<VolumeInfo> {
    let volumes = self.volumes(cx);
    if self.search_query.is_empty() {
      return volumes.clone();
    }

    let query = self.search_query.to_lowercase();
    volumes
      .iter()
      .filter(|v| {
        v.name.to_lowercase().contains(&query)
          || v.driver.to_lowercase().contains(&query)
          || v.mountpoint.to_lowercase().contains(&query)
      })
      .cloned()
      .collect()
  }

  pub fn set_search_query(&mut self, query: String) {
    self.search_query = query;
  }

  /// `(in_use, volumes)` pairs, in-use first; empty sections are dropped.
  fn sections(&self, cx: &App) -> Vec<(bool, Vec<VolumeInfo>)> {
    let containers = &self.docker_state.read(cx).containers;
    let (in_use, unused): (Vec<_>, Vec<_>) = self
      .filtered_volumes(cx)
      .into_iter()
      .partition(|v| v.is_in_use() || containers.iter().any(|c| c.volumes_used.iter().any(|u| u == &v.name)));
    [(true, in_use), (false, unused)]
      .into_iter()
      .filter(|(_, vols)| !vols.is_empty())
      .collect()
  }

  fn volume_at(&self, ix: IndexPath, cx: &App) -> Option<(bool, VolumeInfo)> {
    let (in_use, volumes) = self.sections(cx).into_iter().nth(ix.section)?;
    volumes.into_iter().nth(ix.row).map(|v| (in_use, v))
  }
}

impl ListDelegate for VolumeListDelegate {
  type Item = ListItem;

  fn sections_count(&self, cx: &App) -> usize {
    self.sections(cx).len()
  }

  fn items_count(&self, section: usize, cx: &App) -> usize {
    self.sections(cx).get(section).map_or(0, |(_, vols)| vols.len())
  }

  fn render_section_header(
    &mut self,
    section: usize,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) -> Option<impl IntoElement> {
    let sections = self.sections(cx);
    let (in_use, volumes) = sections.get(section)?;
    let title = if *in_use { "In use" } else { "Unused" };
    Some(section_label(title, Some(volumes.len()), cx))
  }

  fn render_item(
    &mut self,
    ix: IndexPath,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) -> Option<Self::Item> {
    let (is_in_use, volume) = self.volume_at(ix, cx)?;

    // Use global selection as single source of truth
    let global_selection = &self.docker_state.read(cx).selection;
    let is_selected = matches!(global_selection, Selection::Volume(name) if *name == volume.name);
    let volume_name = volume.name.clone();
    let anonymous = is_anonymous(&volume_name);

    let title = if anonymous {
      "Anonymous volume".to_string()
    } else {
      volume_name.clone()
    };
    let short_id = if anonymous {
      volume_name[..12].to_string()
    } else {
      String::new()
    };
    let size_text = if volume.usage_data.is_some() {
      volume.display_size()
    } else {
      String::new()
    };
    let has_meta = !short_id.is_empty() || !size_text.is_empty();

    let name = volume_name.clone();
    let row = SharedString::from(format!("vol-{volume_name}"));

    let menu_button = Button::new(SharedString::from(format!("{row}-menu")))
      .icon(IconName::Ellipsis)
      .ghost()
      .xsmall()
      .dropdown_menu({
        let name = name.clone();
        move |menu, _window, _cx| {
          let name_backup = name.clone();
          let name_restore = name.clone();
          let name_clone = name.clone();
          let name_delete = name.clone();
          menu
            .item(
              PopupMenuItem::new("Backup...")
                .icon(IconName::ArrowDown)
                .on_click(move |_, w, cx| {
                  crate::ui::volumes::prompt_backup_volume(name_backup.clone(), w, cx);
                }),
            )
            .item(
              PopupMenuItem::new("Restore...")
                .icon(IconName::ArrowUp)
                .on_click(move |_, w, cx| {
                  crate::ui::volumes::prompt_restore_volume(name_restore.clone(), w, cx);
                }),
            )
            .item(
              PopupMenuItem::new("Clone...")
                .icon(Icon::new(AppIcon::Copy))
                .on_click(move |_, w, cx| {
                  crate::ui::volumes::prompt_clone_volume(name_clone.clone(), w, cx);
                }),
            )
            .separator()
            .item(
              PopupMenuItem::new("Delete…")
                .icon(Icon::new(AppIcon::Trash))
                .on_click(move |_, window, cx| {
                  Destructive::DeleteVolume {
                    name: name_delete.clone(),
                  }
                  .request(window, cx);
                }),
            )
        }
      });

    let (tone, status) = if is_in_use {
      (Tone::Success, "In use")
    } else {
      (Tone::Neutral, "Unused")
    };
    let row_el = ResourceRow::new(title)
      .leading(icon_tile(
        Icon::new(AppIcon::Volume),
        if is_in_use { Tone::Accent } else { Tone::Neutral },
        cx,
      ))
      .title_suffix(meta_chip(volume.driver.clone(), cx))
      .when(has_meta, |el| el.meta(meta_line([short_id, size_text], cx)))
      .trailing(status_badge(status, tone, cx))
      .trailing(menu_button);

    let item = ListItem::new(row)
      .px(px(8.))
      .py(px(2.))
      .rounded(px(8.))
      .selected(is_selected)
      .child(row_el);

    Some(item)
  }

  fn set_selected_index(
    &mut self,
    _ix: Option<IndexPath>,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) {
    // Selection is managed globally via DockerState.selection
    cx.notify();
  }
}

/// Self-contained volume list component
pub struct VolumeList {
  docker_state: Entity<DockerState>,
  list_state: Entity<ListState<VolumeListDelegate>>,
  search_input: Option<Entity<InputState>>,
  search_visible: bool,
  search_query: String,
}

impl VolumeList {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let docker_state = docker_state(cx);

    let delegate = VolumeListDelegate {
      docker_state: docker_state.clone(),
      search_query: String::new(),
    };

    let list_state = cx.new(|cx| ListState::new(delegate, window, cx));

    // Subscribe to list events
    cx.subscribe(&list_state, |_this, state, event: &ListEvent, cx| match event {
      ListEvent::Select(ix) | ListEvent::Confirm(ix) => {
        if let Some((_, volume)) = state.read(cx).delegate().volume_at(*ix, cx) {
          cx.emit(VolumeListEvent::Selected(Box::new(volume)));
        }
      }
      ListEvent::Cancel => {}
    })
    .detach();

    // Subscribe to docker state changes to refresh list
    cx.subscribe(&docker_state, |this, _state, event: &StateChanged, cx| {
      if matches!(
        event,
        StateChanged::VolumesUpdated | StateChanged::ContainersUpdated | StateChanged::SelectionChanged
      ) {
        this.list_state.update(cx, |_state, cx| {
          cx.notify();
        });
        cx.notify();
      }
    })
    .detach();

    Self {
      docker_state,
      list_state,
      search_input: None,
      search_visible: false,
      search_query: String::new(),
    }
  }

  fn ensure_search_input(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    if self.search_input.is_none() {
      let input_state = cx.new(|cx| InputState::new(window, cx).placeholder("Search volumes..."));
      self.search_input = Some(input_state);
    }
  }

  fn sync_search_query(&mut self, cx: &mut Context<'_, Self>) {
    if let Some(input) = &self.search_input {
      let current_text = input.read(cx).text().to_string();
      if current_text != self.search_query {
        current_text.clone_into(&mut self.search_query);
        self.list_state.update(cx, |state, cx| {
          state.delegate_mut().set_search_query(current_text);
          cx.notify();
        });
      }
    }
  }

  fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.search_visible = !self.search_visible;
    if self.search_visible {
      self.ensure_search_input(window, cx);
    } else {
      self.search_query.clear();
      self.search_input = None;
      self.list_state.update(cx, |state, cx| {
        state.delegate_mut().set_search_query(String::new());
        cx.notify();
      });
    }
    cx.notify();
  }

  fn render_empty(cx: &mut Context<'_, Self>) -> gpui_kit::Div {
    empty_state(
      Icon::new(AppIcon::Volume),
      "No volumes yet",
      "Volumes keep container data across restarts. Create one here, or let a container or compose project create it.",
      vec![
        Button::new("empty-create")
          .label("Create volume")
          .icon(Icon::new(AppIcon::Plus))
          .primary()
          .small()
          .on_click(|_, window, cx| crate::ui::dialogs::open_create_volume_dialog(window, cx))
          .into_any_element(),
        Button::new("empty-copy")
          .label("Copy docker volume create mydata")
          .icon(IconName::Copy)
          .ghost()
          .small()
          .on_click(|_, _, cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
              "docker volume create mydata".to_string(),
            ));
          })
          .into_any_element(),
      ],
      cx,
    )
  }

  /// Sum of known volume sizes; `None` when the daemon reported none
  /// (the list endpoint omits usage data).
  fn calculate_total_size(&self, cx: &App) -> Option<String> {
    let state = self.docker_state.read(cx);
    let sizes: Vec<i64> = state
      .volumes
      .iter()
      .filter_map(|v| v.usage_data.as_ref().map(|u| u.size))
      .filter(|size| *size >= 0)
      .collect();
    (!sizes.is_empty()).then(|| bytesize::ByteSize(u64::try_from(sizes.iter().sum::<i64>()).unwrap_or(0)).to_string())
  }

  fn render_no_results(&self, cx: &mut Context<'_, Self>) -> gpui_kit::Div {
    empty_state(
      Icon::new(AppIcon::Search),
      "No matches",
      format!("No volumes match \"{}\".", self.search_query),
      Vec::new(),
      cx,
    )
  }
}

impl gpui_kit::EventEmitter<VolumeListEvent> for VolumeList {}

impl Render for VolumeList {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let state = self.docker_state.read(cx);
    let total_count = state.volumes.len();
    let volumes_state = state.volumes_state.clone();
    let total_size = self.calculate_total_size(cx);

    // Get filtered count
    let filtered_count = self.list_state.read(cx).delegate().filtered_volumes(cx).len();
    let is_filtering = !self.search_query.is_empty();
    let volumes_empty = filtered_count == 0;

    let search_visible = self.search_visible;

    // Ensure search input exists if visible and sync query
    if search_visible {
      self.ensure_search_input(window, cx);
      self.sync_search_query(cx);
    }

    let subtitle = match &volumes_state {
      LoadState::NotLoaded | LoadState::Loading => "Loading...".to_string(),
      LoadState::Error(_) => "Error loading".to_string(),
      LoadState::Loaded => {
        let count = if is_filtering {
          format!("{filtered_count} of {total_count} volumes")
        } else if total_count == 1 {
          "1 volume".to_string()
        } else {
          format!("{total_count} volumes")
        };
        match total_size {
          Some(size) => format!("{count} · {size}"),
          None => count,
        }
      }
    };

    let toolbar = PageHeader::new("Volumes")
      .subtitle(subtitle)
      .action(
        toolbar_button("search", Icon::new(AppIcon::Search), "Search", search_visible).on_click(cx.listener(
          |this, _ev, window, cx| {
            this.toggle_search(window, cx);
          },
        )),
      )
      .action(
        Button::new("volume-create")
          .label("Create")
          .icon(Icon::new(AppIcon::Plus))
          .primary()
          .small()
          .on_click(|_, window, cx| crate::ui::dialogs::open_create_volume_dialog(window, cx)),
      );

    let search_bar = search_visible.then(|| {
      let clear = (!self.search_query.is_empty()).then(|| {
        Button::new("clear-search")
          .icon(IconName::Close)
          .ghost()
          .xsmall()
          .on_click(cx.listener(|this, _ev, window, cx| {
            this.toggle_search(window, cx);
          }))
      });
      let input = self
        .search_input
        .clone()
        .map(|input| Input::new(&input).small().appearance(false).w_full());
      search_bar(div().children(input), clear, cx)
    });

    let content: gpui_kit::Div = match &volumes_state {
      LoadState::NotLoaded | LoadState::Loading => render_loading("volumes", cx),
      LoadState::Error(e) => {
        let error_msg = e.clone();
        render_error(
          "volumes",
          &error_msg,
          |_ev, _window, cx| {
            services::refresh_volumes(cx);
          },
          cx,
        )
      }
      LoadState::Loaded => {
        if volumes_empty && !is_filtering {
          Self::render_empty(cx)
        } else if volumes_empty && is_filtering {
          self.render_no_results(cx)
        } else {
          div()
            .size_full()
            .px(px(8.))
            .py(px(4.))
            .child(List::new(&self.list_state))
        }
      }
    };

    div()
      .size_full()
      .flex()
      .flex_col()
      .overflow_hidden()
      .child(toolbar)
      .children(search_bar)
      .child(
        div()
          .id("volume-list-scroll")
          .flex_1()
          .min_h_0()
          .overflow_hidden()
          .child(content),
      )
  }
}
