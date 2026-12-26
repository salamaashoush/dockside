use std::rc::Rc;

use dockside_core::kubernetes::{
  ConfigMapInfo, CronJobInfo, DaemonSetInfo, DeploymentInfo, IngressInfo, JobInfo, PodSelector, PvcInfo, SecretInfo,
  ServiceInfo, StatefulSetInfo,
};
use gpui_kit::{App, SharedString, Window};

use super::data::DataPane;
use super::forwards::forward_action;
use super::related::{RelatedPane, jobs_of, pods_mounting, pods_of};
use super::scale_dialog::open_scale_dialog;
use super::{ObjectScreen, age_column, name_column, namespace_column, status_column};
use crate::assets::AppIcon;
use crate::services::{self, LogSource};
use crate::state::{DetailTab, ObjectRef, StoredObject};
use crate::ui::components::Tone;
use crate::ui::resource::{Action, Cell, ColumnSpec, Create, Fact, Item, LogRequest, LogsPane, Noun, Pane, Section};

const WORKLOAD_TABS: &[DetailTab] = &[
  DetailTab::Info,
  DetailTab::Pods,
  DetailTab::Logs,
  DetailTab::Yaml,
  DetailTab::Events,
];
const PLAIN_TABS: &[DetailTab] = &[DetailTab::Info, DetailTab::Yaml, DetailTab::Events];
const DATA_TABS: &[DetailTab] = &[DetailTab::Info, DetailTab::Data, DetailTab::Yaml, DetailTab::Events];

const IMAGE: &str = "image";
const KEYS: &str = "keys";

fn ready_status(ready: i32, desired: i32) -> (SharedString, Tone) {
  let tone = match (ready, desired) {
    (_, 0) => Tone::Neutral,
    (ready, desired) if ready >= desired => Tone::Success,
    (0, _) => Tone::Danger,
    _ => Tone::Warning,
  };
  let label = if desired == 0 {
    "Scaled to zero".to_string()
  } else {
    format!("{ready}/{desired} ready")
  };
  (label.into(), tone)
}

/// Actions shared by everything that runs a set of pods. `replicas` is `None`
/// for workloads whose size follows the cluster.
fn workload_actions(object: ObjectRef, replicas: Option<i32>) -> Vec<Action> {
  let mut actions = vec![forward_action(&object)];
  if let Some(replicas) = replicas {
    let object = object.clone();
    actions.push(
      Action::new(
        "Scale…",
        gpui_kit::component::IconName::Settings2,
        move |window, cx| {
          open_scale_dialog(object.clone(), replicas, window, cx);
        },
      )
      .prominent(),
    );
  }
  actions.push(
    Action::new("Rolling restart", AppIcon::Restart, move |_, cx| {
      services::rollout_restart(&object, cx);
    })
    .prominent(),
  );
  actions
}

/// The pods of a workload, or what they write.
fn workload_pane<T: StoredObject>(
  object: &T,
  selector: fn(&T) -> &PodSelector,
  tab: DetailTab,
  window: &mut Window,
  cx: &mut App,
) -> Pane {
  if tab != DetailTab::Logs {
    return RelatedPane::open("pods", pods_of(object.clone(), selector), cx);
  }
  let source = LogSource::Pods(selector(object).clone());
  let namespace = object.namespace().to_string();
  let start = Rc::new(move |_: LogRequest, chunks, cx: &mut App| {
    services::follow_logs(source.clone(), namespace.clone(), chunks, cx)
  });
  LogsPane::open(Vec::new(), false, start, window, cx)
}

fn items(icon: AppIcon, values: &[String]) -> Vec<Item> {
  values.iter().map(|value| Item::new(icon, value.clone())).collect()
}

/// Names a browser can open, unless they stand for several.
fn hosts(names: &[String]) -> Vec<Item> {
  let host = |name: &String| {
    let item = Item::new(AppIcon::Network, name.clone());
    if name.contains('*') {
      return item;
    }
    let url = format!("http://{name}");
    item.opens(move |cx| cx.open_url(&url))
  };
  names.iter().map(host).collect()
}

impl ObjectScreen for DeploymentInfo {
  const NOUN: Noun = Noun {
    one: "deployment",
    many: "deployments",
  };
  const ICON: AppIcon = AppIcon::Deployment;
  const COLUMNS: &'static [ColumnSpec] = <StatefulSetInfo as ObjectScreen>::COLUMNS;
  const TABS: &'static [DetailTab] = WORKLOAD_TABS;
  const CREATE: Option<Create> = Some(Create {
    label: "Create deployment…",
    open: super::create::open_deployment,
  });

  fn status(&self) -> Option<(SharedString, Tone)> {
    if self.replicas > 0 && self.updated_replicas < self.replicas {
      return Some((
        format!("Updating {}/{}", self.updated_replicas, self.replicas).into(),
        Tone::Info,
      ));
    }
    Some(ready_status(self.ready_replicas, self.replicas))
  }

  fn cell(&self, _: &'static str, _cx: &App) -> Cell {
    Cell::Code(self.images.join(", ").into())
  }

  fn sections(&self, _cx: &App) -> Vec<Section> {
    let tone = ready_status(self.ready_replicas, self.replicas).1;
    vec![
      Section::counts(
        "Replicas",
        vec![
          ("Ready", self.ready_replicas.into(), tone),
          ("Up to date", self.updated_replicas.into(), Tone::Neutral),
          ("Available", self.available_replicas.into(), Tone::Neutral),
          ("Desired", self.replicas.into(), Tone::Neutral),
        ],
      ),
      Section::Items("Images", items(AppIcon::Image, &self.images)),
    ]
  }

  fn actions(&self) -> Vec<Action> {
    let mut actions = workload_actions(ObjectRef::of(self), Some(self.replicas));
    let (name, namespace) = (self.name.clone(), self.namespace.clone());
    actions.push(Action::new(
      "Roll back",
      gpui_kit::component::IconName::Undo2,
      move |_, cx| {
        services::rollback_deployment(name.clone(), namespace.clone(), cx);
      },
    ));
    actions
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    Some(workload_pane(self, |deployment| &deployment.selector, tab, window, cx))
  }
}

impl ObjectScreen for ServiceInfo {
  const NOUN: Noun = Noun {
    one: "service",
    many: "services",
  };
  const ICON: AppIcon = AppIcon::Service;
  const COLUMNS: &'static [ColumnSpec] = &[
    name_column(),
    ColumnSpec::new("type", "Type", 110.),
    namespace_column(),
    ColumnSpec::new("address", "Address", 160.).secondary(),
    ColumnSpec::new("ports", "Ports", 180.).secondary(),
    age_column(),
  ];
  const TABS: &'static [DetailTab] = WORKLOAD_TABS;
  const CREATE: Option<Create> = Some(Create {
    label: "Create service…",
    open: super::create::open_service,
  });

  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    match column {
      "type" => Cell::text(self.service_type.clone()),
      "address" => Cell::Code(service_address(self).into()),
      _ => Cell::Code(self.ports_display().into()),
    }
  }

  fn facts(&self) -> Vec<Fact> {
    vec![
      Fact::new("Type", self.service_type.clone()),
      Fact::optional("Address", Some(service_address(self))),
      Fact::optional("External", Some(self.external_ips.join(", "))),
    ]
  }

  fn sections(&self, _cx: &App) -> Vec<Section> {
    let ports = self.ports.iter().map(|port| {
      let node = port.node_port.map(|node| format!(", and {node} on every node"));
      Item::new(
        AppIcon::Network,
        port.name.clone().unwrap_or_else(|| format!("Port {}", port.port)),
      )
      .detail(format!(
        "{} leads to {} in the pods{}",
        port.port,
        port.target_port,
        node.unwrap_or_default()
      ))
      .badge(port.protocol.clone(), Tone::Neutral)
    });
    vec![
      Section::Items("Ports", ports.collect()),
      Section::pairs("Selects pods with", &self.selector),
    ]
  }

  fn actions(&self) -> Vec<Action> {
    vec![forward_action(&ObjectRef::of(self)).prominent()]
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    Some(workload_pane(self, |service| &service.pods, tab, window, cx))
  }
}

fn service_address(service: &ServiceInfo) -> String {
  match service.cluster_ip.as_deref() {
    Some("None") => "Headless".into(),
    Some(ip) => ip.into(),
    None => String::new(),
  }
}

impl ObjectScreen for StatefulSetInfo {
  const NOUN: Noun = Noun {
    one: "stateful set",
    many: "stateful sets",
  };
  const ICON: AppIcon = AppIcon::Deployment;
  const COLUMNS: &'static [ColumnSpec] = &[
    name_column(),
    status_column(),
    namespace_column(),
    ColumnSpec::new(IMAGE, "Images", 280.).secondary(),
    age_column(),
  ];
  const TABS: &'static [DetailTab] = WORKLOAD_TABS;

  fn status(&self) -> Option<(SharedString, Tone)> {
    Some(ready_status(self.ready_replicas, self.replicas))
  }

  fn cell(&self, _: &'static str, _cx: &App) -> Cell {
    Cell::Code(self.images.join(", ").into())
  }

  fn sections(&self, _cx: &App) -> Vec<Section> {
    let tone = ready_status(self.ready_replicas, self.replicas).1;
    vec![
      Section::counts(
        "Replicas",
        vec![
          ("Ready", self.ready_replicas.into(), tone),
          ("Desired", self.replicas.into(), Tone::Neutral),
        ],
      ),
      Section::Items("Images", items(AppIcon::Image, &self.images)),
    ]
  }

  fn actions(&self) -> Vec<Action> {
    workload_actions(ObjectRef::of(self), Some(self.replicas))
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    Some(workload_pane(self, |set| &set.selector, tab, window, cx))
  }
}

impl ObjectScreen for DaemonSetInfo {
  const NOUN: Noun = Noun {
    one: "daemon set",
    many: "daemon sets",
  };
  const ICON: AppIcon = AppIcon::Deployment;
  const COLUMNS: &'static [ColumnSpec] = <StatefulSetInfo as ObjectScreen>::COLUMNS;
  const TABS: &'static [DetailTab] = WORKLOAD_TABS;

  fn status(&self) -> Option<(SharedString, Tone)> {
    if self.desired == 0 {
      return Some(("No matching nodes".into(), Tone::Neutral));
    }
    Some(ready_status(self.ready, self.desired))
  }

  fn cell(&self, _: &'static str, _cx: &App) -> Cell {
    Cell::Code(self.images.join(", ").into())
  }

  fn sections(&self, _cx: &App) -> Vec<Section> {
    let tone = ready_status(self.ready, self.desired).1;
    vec![
      Section::counts(
        "Pods on nodes",
        vec![
          ("Ready", self.ready.into(), tone),
          ("Current", self.current.into(), Tone::Neutral),
          ("Desired", self.desired.into(), Tone::Neutral),
        ],
      ),
      Section::Items("Images", items(AppIcon::Image, &self.images)),
    ]
  }

  fn actions(&self) -> Vec<Action> {
    workload_actions(ObjectRef::of(self), None)
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    Some(workload_pane(self, |set| &set.selector, tab, window, cx))
  }
}

impl ObjectScreen for JobInfo {
  const NOUN: Noun = Noun {
    one: "job",
    many: "jobs",
  };
  const ICON: AppIcon = AppIcon::Pod;
  const COLUMNS: &'static [ColumnSpec] = &[
    name_column(),
    status_column(),
    namespace_column(),
    ColumnSpec::new("completions", "Completions", 110.).secondary(),
    ColumnSpec::new("duration", "Duration", 110.).secondary(),
    age_column(),
  ];
  const TABS: &'static [DetailTab] = WORKLOAD_TABS;

  fn status(&self) -> Option<(SharedString, Tone)> {
    Some(if self.succeeded >= self.completions {
      ("Completed".into(), Tone::Success)
    } else if self.gave_up {
      ("Failed".into(), Tone::Danger)
    } else if self.failed > 0 {
      ("Retrying".into(), Tone::Warning)
    } else {
      ("Running".into(), Tone::Info)
    })
  }

  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    match column {
      "completions" => Cell::Ranked(self.completions_display().into(), self.succeeded.into()),
      _ => Cell::text(self.duration.clone()),
    }
  }

  fn facts(&self) -> Vec<Fact> {
    vec![
      Fact::new("Duration", self.duration.clone()),
      Fact::optional("Cron job", self.cron_job.clone()),
    ]
  }

  fn sections(&self, _cx: &App) -> Vec<Section> {
    let failed = if self.failed > 0 { Tone::Danger } else { Tone::Neutral };
    vec![Section::counts(
      "Runs",
      vec![
        ("Succeeded", self.succeeded.into(), Tone::Neutral),
        ("Failed", self.failed.into(), failed),
        ("Needed", self.completions.into(), Tone::Neutral),
      ],
    )]
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    Some(workload_pane(self, |job| &job.selector, tab, window, cx))
  }
}

impl ObjectScreen for CronJobInfo {
  const NOUN: Noun = Noun {
    one: "cron job",
    many: "cron jobs",
  };
  const ICON: AppIcon = AppIcon::Pod;
  const COLUMNS: &'static [ColumnSpec] = &[
    name_column(),
    status_column(),
    namespace_column(),
    ColumnSpec::new("schedule", "Schedule", 140.).secondary(),
    ColumnSpec::new("last_run", "Last run", 110.).secondary(),
    age_column(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Info, DetailTab::Jobs, DetailTab::Yaml, DetailTab::Events];

  fn status(&self) -> Option<(SharedString, Tone)> {
    Some(if self.suspend {
      ("Suspended".into(), Tone::Warning)
    } else if self.active > 0 {
      ("Running".into(), Tone::Info)
    } else {
      ("Scheduled".into(), Tone::Success)
    })
  }

  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    match column {
      "schedule" => Cell::Code(self.schedule.clone().into()),
      _ => Cell::text(self.last_schedule.clone()),
    }
  }

  fn facts(&self) -> Vec<Fact> {
    vec![
      Fact::new("Schedule", self.schedule.clone()),
      Fact::optional("Last run", Some(self.last_schedule.clone())),
      Fact::new("Active runs", self.active.to_string()),
    ]
  }

  fn actions(&self) -> Vec<Action> {
    let run = {
      let (name, namespace) = (self.name.clone(), self.namespace.clone());
      Action::new("Run now", AppIcon::Play, move |_, cx| {
        services::trigger_cronjob(&name, namespace.clone(), cx);
      })
      .prominent()
    };
    let (name, namespace, suspend) = (self.name.clone(), self.namespace.clone(), !self.suspend);
    let (label, icon) = if suspend {
      ("Suspend", AppIcon::Pause)
    } else {
      ("Resume", AppIcon::Play)
    };
    vec![
      run,
      Action::new(label, icon, move |_, cx| {
        services::set_cronjob_suspend(&name, namespace.clone(), suspend, cx);
      }),
    ]
  }

  fn pane(&self, _: DetailTab, _window: &mut Window, cx: &mut App) -> Option<Pane> {
    Some(RelatedPane::open("jobs", jobs_of(self), cx))
  }
}

impl ObjectScreen for IngressInfo {
  const NOUN: Noun = Noun {
    one: "ingress",
    many: "ingresses",
  };
  const ICON: AppIcon = AppIcon::Service;
  const COLUMNS: &'static [ColumnSpec] = &[
    name_column(),
    ColumnSpec::new("hosts", "Hosts", 300.),
    namespace_column(),
    ColumnSpec::new("class", "Class", 110.).secondary(),
    ColumnSpec::new("addresses", "Addresses", 150.).secondary(),
    age_column(),
  ];
  const TABS: &'static [DetailTab] = PLAIN_TABS;

  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    match column {
      // Wildcard hosts are patterns, not addresses a browser can open.
      "hosts" if self.hosts.iter().any(|host| host.contains('*')) => Cell::Code(self.hosts.join(", ").into()),
      "hosts" => Cell::Links(
        self
          .hosts
          .iter()
          .map(|host| (host.clone().into(), Some(format!("http://{host}").into())))
          .collect(),
      ),
      "class" => Cell::optional(self.class_name.as_ref()),
      _ => Cell::Code(self.addresses.join(", ").into()),
    }
  }

  fn facts(&self) -> Vec<Fact> {
    vec![Fact::optional("Class", self.class_name.clone())]
  }

  fn sections(&self, _cx: &App) -> Vec<Section> {
    vec![
      Section::Items("Hosts", hosts(&self.hosts)),
      Section::Items("Addresses", items(AppIcon::Network, &self.addresses)),
    ]
  }
}

impl ObjectScreen for PvcInfo {
  const NOUN: Noun = Noun {
    one: "volume claim",
    many: "volume claims",
  };
  const ICON: AppIcon = AppIcon::Volume;
  const COLUMNS: &'static [ColumnSpec] = &[
    name_column(),
    status_column(),
    namespace_column(),
    ColumnSpec::new("capacity", "Capacity", 100.),
    ColumnSpec::new("class", "Storage class", 140.).secondary(),
    ColumnSpec::new("access", "Access", 150.).secondary(),
    age_column(),
  ];
  const TABS: &'static [DetailTab] = PLAIN_TABS;

  fn status(&self) -> Option<(SharedString, Tone)> {
    let tone = match self.status.as_str() {
      "Bound" => Tone::Success,
      "Pending" => Tone::Warning,
      "Lost" => Tone::Danger,
      _ => Tone::Neutral,
    };
    Some((self.status.clone().into(), tone))
  }

  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    match column {
      "capacity" => Cell::text(self.capacity.clone()),
      "class" => Cell::optional(self.storage_class.as_ref()),
      _ => Cell::text(self.access_modes.join(", ")),
    }
  }

  fn facts(&self) -> Vec<Fact> {
    vec![
      Fact::optional("Capacity", Some(self.capacity.clone())),
      Fact::optional("Access modes", Some(self.access_modes.join(", "))),
      Fact::optional("Storage class", self.storage_class.clone()),
      Fact::optional("Volume", self.volume_name.clone()),
    ]
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    vec![Section::Items("Mounted by", pods_mounting(self, cx))]
  }
}

fn key_count(keys: &[String]) -> Cell {
  Cell::Ranked(
    keys.len().to_string().into(),
    i64::try_from(keys.len()).unwrap_or(i64::MAX),
  )
}

impl ObjectScreen for SecretInfo {
  const NOUN: Noun = Noun {
    one: "secret",
    many: "secrets",
  };
  const ICON: AppIcon = AppIcon::Config;
  const COLUMNS: &'static [ColumnSpec] = &[
    name_column(),
    ColumnSpec::new("type", "Type", 220.).secondary(),
    namespace_column(),
    ColumnSpec::new(KEYS, "Keys", 80.),
    age_column(),
  ];
  const TABS: &'static [DetailTab] = DATA_TABS;
  const CREATE: Option<Create> = Some(Create {
    label: "Create secret…",
    open: super::create::open_secret,
  });

  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    match column {
      KEYS => key_count(&self.keys),
      _ => Cell::Code(self.secret_type.clone().into()),
    }
  }

  fn facts(&self) -> Vec<Fact> {
    vec![Fact::new("Type", self.secret_type.clone())]
  }

  fn sections(&self, _cx: &App) -> Vec<Section> {
    vec![Section::Items("Keys", items(AppIcon::Config, &self.keys))]
  }

  fn pane(&self, _: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    Some(DataPane::open(ObjectRef::of(self), window, cx))
  }
}

impl ObjectScreen for ConfigMapInfo {
  const NOUN: Noun = Noun {
    one: "config map",
    many: "config maps",
  };
  const ICON: AppIcon = AppIcon::Config;
  const COLUMNS: &'static [ColumnSpec] = &[
    name_column(),
    namespace_column(),
    ColumnSpec::new(KEYS, "Keys", 80.),
    age_column(),
  ];
  const TABS: &'static [DetailTab] = DATA_TABS;
  const CREATE: Option<Create> = Some(Create {
    label: "Create config map…",
    open: super::create::open_config_map,
  });

  fn cell(&self, _: &'static str, _cx: &App) -> Cell {
    key_count(&self.keys)
  }

  fn sections(&self, _cx: &App) -> Vec<Section> {
    vec![Section::Items("Keys", items(AppIcon::Config, &self.keys))]
  }

  fn pane(&self, _: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    Some(DataPane::open(ObjectRef::of(self), window, cx))
  }
}
