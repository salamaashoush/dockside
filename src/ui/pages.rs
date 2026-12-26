//! Every page there is to go to. The sidebar, the finder, the menus' keys and
//! the shortcuts sheet all read this list.

use gpui_kit::component::{Icon, IconName};
use gpui_kit::{Action, App};

use crate::assets::AppIcon;
use crate::keybindings::{
  GoToActivityMonitor, GoToCompose, GoToContainers, GoToDeployments, GoToImages, GoToMachines, GoToNetworks, GoToPods,
  GoToServices, GoToSettings, GoToVolumes,
};
use crate::state::{CurrentView, settings_state};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
  /// In the sidebar, under this heading.
  Sidebar(&'static str),
  /// A tab of the page that covers it.
  Tab,
  /// Apart from the others, at the bottom of the sidebar.
  Footer,
}

pub struct Page {
  pub view: CurrentView,
  pub name: &'static str,
  pub icon: Icon,
  pub place: Place,
  /// Pages shown as tabs of this one.
  pub tabs: &'static [CurrentView],
  /// Goes there from anywhere.
  pub action: Option<Box<dyn Action>>,
}

impl Page {
  fn new(view: CurrentView, name: &'static str, icon: impl Into<Icon>, place: Place) -> Self {
    Self {
      view,
      name,
      icon: icon.into(),
      place,
      tabs: &[],
      action: None,
    }
  }

  fn tabs(mut self, tabs: &'static [CurrentView]) -> Self {
    self.tabs = tabs;
    self
  }

  fn action(mut self, action: impl Action) -> Self {
    self.action = Some(Box::new(action));
    self
  }

  pub fn covers(&self, view: CurrentView) -> bool {
    self.view == view || self.tabs.contains(&view)
  }
}

pub const OVERVIEW: &str = "Overview";
pub const DOCKER: &str = "Docker";
pub const KUBERNETES: &str = "Kubernetes";
pub const RUNTIMES: &str = "Runtimes";
pub const HEADINGS: [&str; 4] = [OVERVIEW, DOCKER, KUBERNETES, RUNTIMES];

/// In the order the sidebar shows them.
pub fn all() -> Vec<Page> {
  use CurrentView as View;
  use Place::{Footer, Sidebar, Tab};
  vec![
    Page::new(
      View::Dashboard,
      "Dashboard",
      IconName::LayoutDashboard,
      Sidebar(OVERVIEW),
    ),
    Page::new(View::ActivityMonitor, "Activity", AppIcon::Activity, Sidebar(OVERVIEW)).action(GoToActivityMonitor),
    Page::new(View::Logs, "Logs", AppIcon::Logs, Sidebar(OVERVIEW)),
    Page::new(View::CleanUp, "Clean up", AppIcon::Trash, Sidebar(OVERVIEW)),
    Page::new(View::Containers, "Containers", AppIcon::Container, Sidebar(DOCKER)).action(GoToContainers),
    Page::new(View::Compose, "Compose", AppIcon::Compose, Sidebar(DOCKER)).action(GoToCompose),
    Page::new(View::Images, "Images", AppIcon::Image, Sidebar(DOCKER)).action(GoToImages),
    Page::new(View::Builds, "Builds", AppIcon::Activity, Sidebar(DOCKER)),
    Page::new(View::Volumes, "Volumes", AppIcon::Volume, Sidebar(DOCKER)).action(GoToVolumes),
    Page::new(View::Networks, "Networks", AppIcon::Network, Sidebar(DOCKER)).action(GoToNetworks),
    Page::new(View::Clusters, "Clusters", AppIcon::Kubernetes, Sidebar(KUBERNETES)),
    Page::new(View::Cluster, "Nodes", AppIcon::Node, Sidebar(KUBERNETES)).tabs(&[
      View::Nodes,
      View::Events,
      View::Namespaces,
    ]),
    Page::new(View::Events, "Events", AppIcon::Logs, Tab),
    Page::new(View::Namespaces, "Namespaces", AppIcon::Files, Tab),
    Page::new(View::Workloads, "Workloads", AppIcon::Pod, Sidebar(KUBERNETES)).tabs(&[
      View::Pods,
      View::Deployments,
      View::StatefulSets,
      View::DaemonSets,
      View::Jobs,
      View::CronJobs,
    ]),
    Page::new(View::Pods, "Pods", AppIcon::Pod, Tab).action(GoToPods),
    Page::new(View::Deployments, "Deployments", AppIcon::Deployment, Tab).action(GoToDeployments),
    Page::new(View::StatefulSets, "Stateful sets", AppIcon::Deployment, Tab),
    Page::new(View::DaemonSets, "Daemon sets", AppIcon::Deployment, Tab),
    Page::new(View::Jobs, "Jobs", AppIcon::Pod, Tab),
    Page::new(View::CronJobs, "Cron jobs", AppIcon::Pod, Tab),
    Page::new(View::Networking, "Networking", AppIcon::Service, Sidebar(KUBERNETES)).tabs(&[
      View::Services,
      View::Ingresses,
      View::Forwards,
    ]),
    Page::new(View::Services, "Services", AppIcon::Service, Tab).action(GoToServices),
    Page::new(View::Ingresses, "Ingresses", AppIcon::Service, Tab),
    Page::new(View::Forwards, "Port forwards", AppIcon::Service, Tab),
    Page::new(View::Config, "Config", AppIcon::Config, Sidebar(KUBERNETES)).tabs(&[View::ConfigMaps, View::Secrets]),
    Page::new(View::ConfigMaps, "Config maps", AppIcon::Config, Tab),
    Page::new(View::Secrets, "Secrets", AppIcon::Config, Tab),
    Page::new(View::Releases, "Helm", AppIcon::Compose, Sidebar(KUBERNETES)),
    Page::new(View::Storage, "Storage", AppIcon::Volume, Sidebar(KUBERNETES)).tabs(&[View::Pvcs]),
    Page::new(View::Pvcs, "Volume claims", AppIcon::Volume, Tab),
    Page::new(View::Machines, "Machines", AppIcon::Machine, Sidebar(RUNTIMES)).action(GoToMachines),
    Page::new(View::Models, "Models", IconName::Bot, Sidebar(RUNTIMES)),
    Page::new(View::Settings, "Settings", AppIcon::Settings, Footer).action(GoToSettings),
  ]
}

/// The pages of what is turned on.
pub fn available(cx: &App) -> Vec<Page> {
  let has_kubernetes = settings_state(cx).read(cx).settings.kubernetes_enabled;
  let pages = all().into_iter();
  pages
    .filter(|page| has_kubernetes || !page.view.is_kubernetes())
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn every_page_can_be_seen_in_the_sidebar() {
    let pages = all();
    for page in &pages {
      let shown = pages
        .iter()
        .filter(|other| other.place != Place::Tab && other.covers(page.view));
      assert_eq!(shown.count(), 1, "{}", page.name);
      if let Place::Sidebar(heading) = page.place {
        assert!(HEADINGS.contains(&heading), "{heading}");
      }
    }
  }
}
