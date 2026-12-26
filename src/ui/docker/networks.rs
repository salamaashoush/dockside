use dockside_core::docker::{ContainerInfo, NetworkContainer, NetworkInfo};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{
  ActiveTheme, Icon, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{App, Context, Render, SharedString, Subscription, Window, div, prelude::*};

use super::{copy_action, created_cell, muted, pin_action};
use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, FavoriteRef, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::{Tone, status_dot};
use crate::ui::destructive::Destructive;
use crate::ui::resource::{
  Action, BulkAction, Cell, ColumnSpec, Create, Fact, Item, Noun, Pane, Resource, Section, delete_ticked, message,
  pane_scroll, pane_toolbar,
};

fn subnet(network: &NetworkInfo) -> Option<&String> {
  network.ipam.as_ref()?.config.iter().find_map(|c| c.subnet.as_ref())
}

impl Resource for NetworkInfo {
  const NOUN: Noun = Noun {
    one: "network",
    many: "networks",
  };
  const ICON: AppIcon = AppIcon::Network;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 260.),
    ColumnSpec::new("containers", "Containers", 110.),
    ColumnSpec::new("driver", "Driver", 110.).secondary(),
    ColumnSpec::new("subnet", "Subnet", 170.).secondary(),
    ColumnSpec::new("scope", "Scope", 90.).secondary(),
    ColumnSpec::new("created", "Age", 80.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Info, DetailTab::Containers];
  const CREATE: Option<Create> = Some(Create {
    label: "Create network…",
    open: super::create::open_network,
  });

  fn id(&self) -> SharedString {
    self.id.clone().into()
  }

  fn title(&self) -> SharedString {
    self.name.clone().into()
  }

  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    match column {
      "name" => Cell::Name(self.name.clone().into()),
      "containers" => {
        let count = self.container_count();
        Cell::Ranked(count.to_string().into(), i64::try_from(count).unwrap_or(i64::MAX))
      }
      "driver" => Cell::text(self.driver.clone()),
      "subnet" => Cell::Code(subnet(self).cloned().unwrap_or_default().into()),
      "scope" => Cell::text(self.scope.clone()),
      _ => created_cell(self.created),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    None
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    let yes_no = |value: bool| if value { "Yes" } else { "No" };
    let mut facts = vec![
      Fact::new("ID", self.short_id().to_string()),
      Fact::new("Driver", self.driver.clone()),
      Fact::new("Scope", self.scope.clone()),
      Fact::optional("Created", self.created.map(dockside_core::time::format_local)),
      Fact::new("Internal", yes_no(self.internal)),
      Fact::new("IPv6", yes_no(self.enable_ipv6)),
    ];
    if self.is_system_network() {
      facts.push(Fact::new(
        "Built in",
        "Docker needs this network, so it can't be deleted.",
      ));
    }
    let mut sections = vec![Section::Facts(facts)];
    let ranges = self.ipam.iter().flat_map(|ipam| &ipam.config).map(|config| {
      let detail = [("Gateway", &config.gateway), ("Handed out from", &config.ip_range)];
      let detail: Vec<String> = detail
        .into_iter()
        .filter_map(|(label, value)| Some(format!("{label} {}", value.as_ref()?)))
        .collect();
      Item::new(AppIcon::Network, config.subnet.clone().unwrap_or_default()).detail(detail.join(", "))
    });
    sections.push(Section::Items("Addresses", ranges.collect()));
    let members = super::container_items(cx, |container| self.containers.contains_key(&container.id));
    sections.push(Section::Items("Containers", members));
    sections.push(Section::pairs("Options", &self.options));
    sections.push(Section::labels(&self.labels));
    sections
  }

  fn actions(&self, cx: &App) -> Vec<Action> {
    let mut actions = vec![
      copy_action("Copy name", self.name.clone()),
      copy_action("Copy ID", self.id.clone()),
      pin_action(
        FavoriteRef::Network {
          name: self.name.clone(),
          id: self.id.clone(),
        },
        cx,
      ),
    ];
    if !self.is_system_network() {
      let (id, name) = (self.id.clone(), self.name.clone());
      actions.push(
        Action::new("Delete…", AppIcon::Trash, move |window, cx| {
          Destructive::DeleteNetwork {
            id: id.clone(),
            name: name.clone(),
          }
          .request(window, cx);
        })
        .destructive(),
      );
    }
    actions
  }

  fn bulk_actions() -> Vec<BulkAction> {
    vec![
      BulkAction::new("Delete…", AppIcon::Trash, |ids, window, cx| {
        delete_ticked::<Self>(
          &ids,
          "Containers will no longer be able to reach each other through them.",
          |network| {
            (!network.is_system_network()).then(|| Destructive::DeleteNetwork {
              id: network.id.clone(),
              name: network.name.clone(),
            })
          },
          window,
          cx,
        );
      })
      .destructive(),
    ]
  }

  fn pane(&self, tab: DetailTab, _window: &mut Window, cx: &mut App) -> Option<Pane> {
    (tab == DetailTab::Containers).then(|| {
      Pane::new(cx.new(|cx| AttachedPane {
        network_id: self.id.clone(),
        _state: cx.subscribe(&docker_state(cx), |_, _, _, cx| cx.notify()),
      }))
    })
  }

  fn all(cx: &App) -> Vec<Self> {
    docker_state(cx).read(cx).networks.clone()
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).networks_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_networks(cx);
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Network(id) => Some(id.clone().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |network| Selection::Network(network.id.clone()));
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::NetworksUpdated | StateChanged::SelectionChanged | StateChanged::ViewChanged
    )
  }
}

/// The containers on a network, with a way to add and remove them.
struct AttachedPane {
  network_id: String,
  _state: Subscription,
}

impl AttachedPane {
  fn render_connect(&self, network: &NetworkInfo, containers: &[ContainerInfo]) -> impl IntoElement + use<> {
    let mut available: Vec<(String, String)> = containers
      .iter()
      .filter(|c| !network.containers.contains_key(&c.id))
      .map(|c| (c.name.clone(), c.id.clone()))
      .collect();
    available.sort();
    let network_id = self.network_id.clone();
    Button::new("connect-container")
      .label("Connect container")
      .icon(AppIcon::Plus)
      .outline()
      .small()
      .dropdown_menu(move |mut menu, _, _| {
        if available.is_empty() {
          return menu.item(PopupMenuItem::new("Every container is already connected").disabled(true));
        }
        for (name, id) in available.clone() {
          let network_id = network_id.clone();
          menu = menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
            services::connect_container_to_network(network_id.clone(), id.clone(), cx);
          }));
        }
        menu
      })
  }

  fn render_row(
    &self,
    id: String,
    attached: &NetworkContainer,
    container: Option<&ContainerInfo>,
    cx: &App,
  ) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let name: SharedString = attached
      .name
      .clone()
      .unwrap_or_else(|| id.chars().take(12).collect())
      .into();
    let tone = if container.is_some_and(|c| c.state.is_running()) {
      Tone::Success
    } else {
      Tone::Neutral
    };
    let address: SharedString = [&attached.ipv4_address, &attached.ipv6_address]
      .into_iter()
      .flatten()
      .filter(|address| !address.is_empty())
      .cloned()
      .collect::<Vec<_>>()
      .join(", ")
      .into();
    let network_id = self.network_id.clone();
    let opened = id.clone();
    h_flex()
      .id(SharedString::from(format!("attached-{id}")))
      .gap_2()
      .px_2()
      .py_1p5()
      .rounded(theme.radius)
      .hover(|el| el.bg(theme.list_hover))
      .child(status_dot(tone, cx))
      .child(div().flex_1().min_w_0().truncate().text_sm().child(name.clone()))
      .child(
        div()
          .text_xs()
          .font_family(theme.mono_font_family.clone())
          .text_color(muted(cx))
          .child(address),
      )
      .child(
        Button::new(SharedString::from(format!("disconnect-{id}")))
          .icon(IconName::Close)
          .ghost()
          .xsmall()
          .tooltip(format!("Disconnect {name}"))
          .on_click(move |_, _, cx| {
            cx.stop_propagation();
            services::disconnect_container_from_network(network_id.clone(), id.clone(), false, cx);
          }),
      )
      .on_click(move |_, _, cx| services::open_container(&opened, cx))
  }
}

impl Render for AttachedPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let state = docker_state(cx).read(cx);
    let Some(network) = state.networks.iter().find(|n| n.id == self.network_id) else {
      return v_flex();
    };
    // Docker only attaches containers to these when it creates them.
    let is_fixed = matches!(network.driver.as_str(), "host" | "null");
    let mut attached: Vec<_> = network.containers.iter().collect();
    attached.sort_by(|a, b| a.1.name.cmp(&b.1.name));

    let body = if attached.is_empty() {
      message(
        Icon::new(AppIcon::Container),
        "No containers",
        "Running containers on this network appear here.",
        cx,
      )
      .into_any_element()
    } else {
      pane_scroll(
        "attached",
        v_flex().children(attached.into_iter().map(|(id, endpoint)| {
          let container = state.containers.iter().find(|c| c.id == *id);
          self.render_row(id.clone(), endpoint, container, cx)
        })),
      )
      .into_any_element()
    };
    v_flex()
      .size_full()
      .when(!is_fixed, |el| {
        el.child(pane_toolbar(cx).child(self.render_connect(network, &state.containers)))
      })
      .child(div().flex_1().min_h_0().child(body))
  }
}
