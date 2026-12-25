use super::DetailTab;
use dockside_core::kubernetes::K8sKind;
use gpui_kit::{App, AppContext, Entity, EventEmitter, Global};

use dockside_core::colima::{ColimaVm, Machine, MachineId};
use dockside_core::docker::{ContainerInfo, ImageInfo, NetworkInfo, VolumeInfo};
use dockside_core::kubernetes::{
  ConfigMapInfo, CronJobInfo, DaemonSetInfo, DeploymentInfo, EventInfo, IngressInfo, JobInfo, KubeContextInfo,
  NamespaceInfo, NodeInfo, PodInfo, PvcInfo, SecretInfo, ServiceInfo, StatefulSetInfo,
};

use super::app_state::CurrentView;

/// Tab indices for machine detail view
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(usize)]
pub enum MachineDetailTab {
  #[default]
  Info = 0,
  Config = 1,
  Stats = 2,
  Processes = 3,
  Logs = 4,
  Terminal = 5,
  Files = 6,
}

impl MachineDetailTab {
  /// All tabs for Colima VMs
  pub const ALL: [MachineDetailTab; 7] = [
    MachineDetailTab::Info,
    MachineDetailTab::Config,
    MachineDetailTab::Stats,
    MachineDetailTab::Processes,
    MachineDetailTab::Logs,
    MachineDetailTab::Terminal,
    MachineDetailTab::Files,
  ];

  /// Tabs available for Host Docker (no SSH/VM, native processes only)
  pub const HOST_TABS: [MachineDetailTab; 3] = [
    MachineDetailTab::Info,
    MachineDetailTab::Stats,
    MachineDetailTab::Processes,
  ];

  /// The host has no VM to open a shell in or browse.
  pub fn available_for(machine: &Machine) -> &'static [Self] {
    match machine {
      Machine::Host(_) => &Self::HOST_TABS,
      Machine::Colima(_) => &Self::ALL,
    }
  }

  pub fn label(self) -> &'static str {
    match self {
      MachineDetailTab::Info => "Info",
      MachineDetailTab::Config => "Config",
      MachineDetailTab::Stats => "Stats",
      MachineDetailTab::Processes => "Processes",
      MachineDetailTab::Logs => "Logs",
      MachineDetailTab::Terminal => "Terminal",
      MachineDetailTab::Files => "Files",
    }
  }
}

/// Represents the currently selected item across all views
/// This enables keyboard shortcuts to act on the selection
#[derive(Clone, Debug, Default)]
pub enum Selection {
  #[default]
  None,
  Container(ContainerInfo),
  Image(ImageInfo),
  Volume(String),  // Volume name
  Network(String), // Network ID
  Project(String), // Compose project name
  Pod {
    name: String,
    namespace: String,
  },
  Deployment {
    name: String,
    namespace: String,
  },
  Service {
    name: String,
    namespace: String,
  },
  StatefulSet {
    name: String,
    namespace: String,
  },
  DaemonSet {
    name: String,
    namespace: String,
  },
  Job {
    name: String,
    namespace: String,
  },
  CronJob {
    name: String,
    namespace: String,
  },
  Ingress {
    name: String,
    namespace: String,
  },
  Pvc {
    name: String,
    namespace: String,
  },
  Secret {
    name: String,
    namespace: String,
  },
  ConfigMap {
    name: String,
    namespace: String,
  },
  Node(String), // Node name (cluster-scoped)
  Namespace(String),
  Cluster(String),    // Kubeconfig context name
  Event(String),      // Event ID
  Machine(MachineId), // Machine identifier (Host or Colima VM)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ContainerUsage {
  /// `None` until there are two measurements to compare.
  pub cpu_percent: Option<f64>,
  pub memory: u64,
}

/// What inspecting an image adds to its entry in the list.
#[derive(Clone, Debug, Default)]
pub struct ImageDetails {
  pub platform: Option<String>,
  pub config_cmd: Option<Vec<String>>,
  pub config_workdir: Option<String>,
  pub config_env: Vec<(String, String)>,
  pub config_entrypoint: Option<Vec<String>>,
  pub config_exposed_ports: Vec<String>,
  pub history: Vec<dockside_core::docker::ImageHistoryEntry>,
}

/// Whether a cluster answered when asked.
#[derive(Clone, Debug)]
pub enum ClusterCheck {
  Running,
  /// With the server's version.
  Reachable(String),
  Failed(String),
}

/// The latest vulnerability scan of an image.
#[derive(Clone, Debug)]
pub enum ImageScan {
  Running,
  Done(dockside_core::docker::ScanSummary),
  Failed(String),
}

/// Event emitted when docker state changes
#[derive(Clone, Debug)]
pub enum StateChanged {
  MachinesUpdated,
  ContainersUpdated,
  ImagesUpdated,
  VolumesUpdated,
  NetworksUpdated,
  NamespacesUpdated,
  /// Kubeconfig context list (re)loaded.
  KubeContextsUpdated,
  /// Active context changed; every k8s view should reset + reload.
  KubeContextSwitched,
  /// Objects of one Kubernetes kind were listed again.
  ObjectsUpdated(K8sKind),
  ViewChanged,
  SelectionChanged,
  Loading,
  /// The details or the scan of an image changed.
  ImageDetailsUpdated,
  /// Request to open a machine with a specific tab
  MachineTabRequest {
    machine_id: MachineId,
    tab: MachineDetailTab,
  },
  /// Request to open edit dialog for a machine
  EditMachineRequest {
    machine_id: MachineId,
  },
  /// Runtime switched to a different machine
  RuntimeSwitched {
    #[allow(dead_code)]
    machine_id: MachineId,
  },
  /// Resource usage or inspected details of containers changed.
  ContainerDetailsUpdated,
  // Services
  // Deployments
  /// Request to open Host Docker configuration dialog
  ConfigureHostRequest,

  // Secrets
  NodesUpdated,
  NodeMetricsUpdated,
  PodMetricsUpdated,
  EventsUpdated,
}

/// Represents the load state of a resource
#[derive(Clone, Debug, Default, PartialEq)]
pub enum LoadState {
  #[default]
  NotLoaded,
  Loading,
  Loaded,
  Error(String),
}

/// Global docker state - all views subscribe to this
pub struct DockerState {
  // Machine Data (Host + Colima VMs)
  /// All available machines (native Docker host and/or Colima VMs)
  pub machines: Vec<Machine>,
  /// Currently active machine for Docker operations
  pub active_machine: Option<MachineId>,
  /// Engine info of the daemon the client is connected to; `None` while
  /// disconnected. On macOS the daemon lives in a VM, so this is the only
  /// place its version and OS are recorded.
  pub docker_info: Option<dockside_core::docker::DockerHostInfo>,
  /// Why the last attempt to reach the engine failed.
  pub docker_error: Option<String>,

  // Docker Data
  pub containers: Vec<ContainerInfo>,
  /// By container ID, as last measured and inspected.
  pub container_usage: std::collections::HashMap<String, ContainerUsage>,
  pub container_extras: std::collections::HashMap<String, dockside_core::docker::ContainerExtras>,
  /// Remembers the last measurement, which usage is relative to.
  pub container_sampler: dockside_core::docker::StatsSampler,
  pub images: Vec<ImageInfo>,
  /// By image ID, which names the contents, so an entry stays true.
  pub image_details: std::collections::HashMap<String, ImageDetails>,
  pub image_scans: std::collections::HashMap<String, ImageScan>,
  pub volumes: Vec<VolumeInfo>,
  pub networks: Vec<NetworkInfo>,

  // Kubernetes Data
  pub pods: Vec<PodInfo>,
  pub services: Vec<ServiceInfo>,
  pub deployments: Vec<DeploymentInfo>,
  pub secrets: Vec<SecretInfo>,
  pub configmaps: Vec<ConfigMapInfo>,
  pub statefulsets: Vec<StatefulSetInfo>,
  pub daemonsets: Vec<DaemonSetInfo>,
  pub jobs: Vec<JobInfo>,
  pub cronjobs: Vec<CronJobInfo>,
  pub ingresses: Vec<IngressInfo>,
  pub pvcs: Vec<PvcInfo>,
  pub nodes: Vec<NodeInfo>,
  /// True when the active cluster has metrics-server (`metrics.k8s.io`).
  /// Gates the Node detail Metrics tab. Reset on context switch.
  pub api_metrics_server: bool,
  /// node name -> (cpu, memory) raw quantity strings from metrics-server.
  pub node_metrics: std::collections::HashMap<String, (String, String)>,
  /// `namespace/name` -> (cpu millicores, mem bytes) from metrics-server.
  pub pod_metrics: std::collections::HashMap<String, (f64, u64)>,
  pub events: Vec<EventInfo>,
  /// Names to choose from, even where listing namespaces isn't allowed.
  pub namespaces: Vec<String>,
  pub namespace_list: Vec<NamespaceInfo>,
  pub selected_namespace: String,
  pub k8s_available: bool,
  /// Error message for K8s connectivity issues
  pub k8s_error: Option<String>,

  // Multi-cluster (kubeconfig contexts)
  /// All contexts parsed from the resolved kubeconfig.
  pub kube_contexts: Vec<KubeContextInfo>,
  /// By context name, since Dockside started.
  pub cluster_checks: std::collections::HashMap<String, ClusterCheck>,
  /// Name of the active context (None = kubeconfig `current-context`).
  pub active_kube_context: Option<String>,
  /// Bumped on every context switch. In-flight refreshes capture this
  /// before spawning and drop their result if it changed, so a slow
  /// response from a previous context can't overwrite the new one.
  pub kube_context_generation: u64,

  // UI state
  pub current_view: CurrentView,
  pub active_detail_tab: usize,
  /// Currently selected item - used by keyboard shortcuts
  pub selection: Selection,
  /// The detail tab to open once this object's screen is showing it.
  pub requested_tab: Option<(String, DetailTab)>,

  // Loading states - general loading indicator
  pub is_loading: bool,

  // Per-resource load states (tracks loading, loaded, and error)
  pub containers_state: LoadState,
  pub images_state: LoadState,
  pub volumes_state: LoadState,
  pub networks_state: LoadState,
  pub pods_state: LoadState,
  pub services_state: LoadState,
  pub deployments_state: LoadState,
  pub secrets_state: LoadState,
  pub configmaps_state: LoadState,
  pub statefulsets_state: LoadState,
  pub daemonsets_state: LoadState,
  pub jobs_state: LoadState,
  pub cronjobs_state: LoadState,
  pub ingresses_state: LoadState,
  pub pvcs_state: LoadState,
  pub nodes_state: LoadState,
  pub namespaces_state: LoadState,
  pub events_state: LoadState,
  pub machines_state: LoadState,
}

impl DockerState {
  pub fn new() -> Self {
    Self {
      machines: Vec::new(),
      active_machine: None,
      docker_info: None,
      docker_error: None,
      containers: Vec::new(),
      container_usage: std::collections::HashMap::new(),
      container_extras: std::collections::HashMap::new(),
      container_sampler: dockside_core::docker::StatsSampler::default(),
      images: Vec::new(),
      image_details: std::collections::HashMap::new(),
      image_scans: std::collections::HashMap::new(),
      volumes: Vec::new(),
      networks: Vec::new(),
      pods: Vec::new(),
      services: Vec::new(),
      deployments: Vec::new(),
      secrets: Vec::new(),
      configmaps: Vec::new(),
      statefulsets: Vec::new(),
      daemonsets: Vec::new(),
      jobs: Vec::new(),
      cronjobs: Vec::new(),
      ingresses: Vec::new(),
      pvcs: Vec::new(),
      nodes: Vec::new(),
      api_metrics_server: false,
      node_metrics: std::collections::HashMap::new(),
      pod_metrics: std::collections::HashMap::new(),
      events: Vec::new(),
      namespaces: vec!["default".to_string()],
      namespace_list: Vec::new(),
      selected_namespace: "all".to_string(),
      k8s_available: false,
      k8s_error: None,
      kube_contexts: Vec::new(),
      cluster_checks: std::collections::HashMap::new(),
      active_kube_context: None,
      kube_context_generation: 0,
      current_view: CurrentView::default(),
      active_detail_tab: 0,
      selection: Selection::None,
      requested_tab: None,
      is_loading: true,
      // Per-resource load states
      containers_state: LoadState::NotLoaded,
      images_state: LoadState::NotLoaded,
      volumes_state: LoadState::NotLoaded,
      networks_state: LoadState::NotLoaded,
      pods_state: LoadState::NotLoaded,
      services_state: LoadState::NotLoaded,
      secrets_state: LoadState::NotLoaded,
      configmaps_state: LoadState::NotLoaded,
      statefulsets_state: LoadState::NotLoaded,
      daemonsets_state: LoadState::NotLoaded,
      jobs_state: LoadState::NotLoaded,
      cronjobs_state: LoadState::NotLoaded,
      ingresses_state: LoadState::NotLoaded,
      pvcs_state: LoadState::NotLoaded,
      nodes_state: LoadState::NotLoaded,
      namespaces_state: LoadState::NotLoaded,
      events_state: LoadState::NotLoaded,
      deployments_state: LoadState::NotLoaded,
      machines_state: LoadState::NotLoaded,
    }
  }

  // Selection management
  pub fn set_selection(&mut self, selection: Selection) {
    self.selection = selection;
  }

  // Machines

  /// Set all machines (used during init with Host + Colima VMs)
  pub fn set_machines(&mut self, machines: Vec<Machine>) {
    self.machines = machines;
    self.machines_state = LoadState::Loaded;
  }

  /// Update only Colima VMs while preserving the Host machine
  /// This should be used when refreshing Colima VM list to avoid losing the Host
  pub fn set_colima_vms(&mut self, vms: Vec<ColimaVm>) {
    // Keep existing host machine
    let host = self.machines.iter().find(|m| m.is_host()).cloned();

    // Replace with new Colima VMs
    self.machines = vms.into_iter().map(Machine::Colima).collect();

    // Re-add host at beginning if it existed
    if let Some(h) = host {
      self.machines.insert(0, h);
    }

    self.machines_state = LoadState::Loaded;
  }

  /// Get only Colima VMs (for Colima-specific operations)
  pub fn colima_vms(&self) -> impl Iterator<Item = &ColimaVm> {
    self.machines.iter().filter_map(|m| m.as_colima())
  }

  /// Get the host machine if present
  pub fn host(&self) -> Option<&dockside_core::docker::DockerHostInfo> {
    self.machines.iter().find_map(|m| m.as_host())
  }

  /// Find a machine by its ID
  pub fn get_machine(&self, id: &MachineId) -> Option<&Machine> {
    self.machines.iter().find(|m| m.id() == *id)
  }

  /// Find a machine by name (convenience method)
  #[allow(dead_code)]
  pub fn get_machine_by_name(&self, name: &str) -> Option<&Machine> {
    self.machines.iter().find(|m| m.name() == name)
  }

  /// Get the currently active machine
  #[allow(dead_code)]
  pub fn active(&self) -> Option<&Machine> {
    self.active_machine.as_ref().and_then(|id| self.get_machine(id))
  }

  /// Set the active machine
  pub fn set_active(&mut self, id: MachineId) {
    self.active_machine = Some(id);
  }

  /// Clear the active machine
  #[allow(dead_code)]
  pub fn clear_active(&mut self) {
    self.active_machine = None;
  }

  /// Nothing can be listed. What was listed before is no longer true.
  pub fn docker_unavailable(&mut self, reason: &str) {
    self.containers.clear();
    self.images.clear();
    self.volumes.clear();
    self.networks.clear();
    let failed = LoadState::Error(reason.to_string());
    self.containers_state = failed.clone();
    self.images_state = failed.clone();
    self.volumes_state = failed.clone();
    self.networks_state = failed;
  }

  #[cfg(feature = "driver")]
  pub fn set_containers(&mut self, containers: Vec<ContainerInfo>) {
    self.containers = containers;
    self.containers_state = LoadState::Loaded;
  }

  // Images
  #[cfg(feature = "driver")]
  pub fn set_images(&mut self, images: Vec<ImageInfo>) {
    self.images = images;
    self.images_state = LoadState::Loaded;
  }

  // Volumes
  #[cfg(feature = "driver")]
  pub fn set_volumes(&mut self, volumes: Vec<VolumeInfo>) {
    self.volumes = volumes;
    self.volumes_state = LoadState::Loaded;
  }

  // Networks
  #[cfg(feature = "driver")]
  pub fn set_networks(&mut self, networks: Vec<NetworkInfo>) {
    self.networks = networks;
    self.networks_state = LoadState::Loaded;
  }

  // Pods (Kubernetes)
  pub fn set_namespaces(&mut self, namespaces: Vec<NamespaceInfo>) {
    self.namespaces = namespaces.iter().map(|namespace| namespace.name.clone()).collect();
    self.namespace_list = namespaces;
    self.namespaces_state = LoadState::Loaded;
  }

  pub fn set_selected_namespace(&mut self, namespace: String) {
    self.selected_namespace = namespace;
  }

  pub fn set_k8s_available(&mut self, available: bool) {
    self.k8s_available = available;
    if available {
      self.k8s_error = None;
    }
  }

  pub fn set_k8s_error(&mut self, error: Option<String>) {
    self.k8s_error = error;
    if self.k8s_error.is_some() {
      self.k8s_available = false;
    }
  }

  // Multi-cluster contexts

  pub fn set_kube_contexts(&mut self, contexts: Vec<KubeContextInfo>) {
    self.kube_contexts = contexts;
  }

  pub fn set_active_kube_context(&mut self, context: Option<String>) {
    self.active_kube_context = context;
  }

  /// Name shown in the context switcher: the explicit active context, else
  /// whichever context the kubeconfig marks as current.
  pub fn current_kube_context_name(&self) -> Option<String> {
    self
      .active_kube_context
      .clone()
      .or_else(|| self.kube_contexts.iter().find(|c| c.is_current).map(|c| c.name.clone()))
  }

  /// Bump the context generation and return the new value. Callers tag
  /// in-flight refreshes with this so stale results can be discarded.
  pub fn bump_kube_generation(&mut self) -> u64 {
    self.kube_context_generation += 1;
    self.kube_context_generation
  }

  /// Wipe every per-cluster collection back to its empty/NotLoaded state.
  /// Called on a context switch so no resource from the previous cluster
  /// lingers while the new cluster loads. Docker-side state is untouched.
  pub fn clear_k8s_data(&mut self) {
    self.pods.clear();
    self.services.clear();
    self.deployments.clear();
    self.secrets.clear();
    self.configmaps.clear();
    self.statefulsets.clear();
    self.daemonsets.clear();
    self.jobs.clear();
    self.cronjobs.clear();
    self.ingresses.clear();
    self.pvcs.clear();
    self.nodes.clear();
    self.api_metrics_server = false;
    self.node_metrics.clear();
    self.pod_metrics.clear();
    self.events.clear();
    self.namespaces = vec!["default".to_string()];
    self.namespace_list.clear();

    self.pods_state = LoadState::NotLoaded;
    self.services_state = LoadState::NotLoaded;
    self.deployments_state = LoadState::NotLoaded;
    self.secrets_state = LoadState::NotLoaded;
    self.configmaps_state = LoadState::NotLoaded;
    self.statefulsets_state = LoadState::NotLoaded;
    self.daemonsets_state = LoadState::NotLoaded;
    self.jobs_state = LoadState::NotLoaded;
    self.cronjobs_state = LoadState::NotLoaded;
    self.ingresses_state = LoadState::NotLoaded;
    self.pvcs_state = LoadState::NotLoaded;
    self.nodes_state = LoadState::NotLoaded;
    self.namespaces_state = LoadState::NotLoaded;
    self.events_state = LoadState::NotLoaded;

    self.k8s_available = false;
    self.k8s_error = None;

    // Drop any selection that points at a now-gone k8s resource so the
    // detail pane doesn't render a stale object from the old cluster.
    if matches!(
      self.selection,
      Selection::Pod { .. }
        | Selection::Deployment { .. }
        | Selection::Service { .. }
        | Selection::StatefulSet { .. }
        | Selection::DaemonSet { .. }
        | Selection::Job { .. }
        | Selection::CronJob { .. }
        | Selection::Ingress { .. }
        | Selection::Pvc { .. }
        | Selection::Secret { .. }
        | Selection::ConfigMap { .. }
        | Selection::Node(_)
        | Selection::Namespace(_)
        | Selection::Event(_)
    ) {
      self.selection = Selection::None;
    }
  }

  // Services (Kubernetes)
  // Deployments (Kubernetes)
  pub fn get_node(&self, name: &str) -> Option<&NodeInfo> {
    self.nodes.iter().find(|n| n.name == name)
  }

  /// Store metrics-server node usage and mark the API present.
  pub fn set_node_metrics(&mut self, metrics: Vec<(String, String, String)>) {
    self.api_metrics_server = true;
    self.node_metrics = metrics.into_iter().map(|(n, cpu, mem)| (n, (cpu, mem))).collect();
  }

  /// metrics-server absent/unreachable — hide the Metrics tab.
  pub fn clear_node_metrics(&mut self) {
    self.api_metrics_server = false;
    self.node_metrics.clear();
  }

  pub fn node_usage(&self, name: &str) -> Option<&(String, String)> {
    self.node_metrics.get(name)
  }

  /// Store metrics-server pod usage (cpu millicores, mem bytes) keyed
  /// `namespace/name`, and mark the API present.
  pub fn set_pod_metrics(&mut self, metrics: Vec<(String, String, f64, u64)>) {
    self.api_metrics_server = true;
    self.pod_metrics = metrics
      .into_iter()
      .map(|(ns, name, cpu, mem)| (format!("{ns}/{name}"), (cpu, mem)))
      .collect();
  }

  pub fn clear_pod_metrics(&mut self) {
    self.pod_metrics.clear();
  }

  pub fn pod_usage(&self, namespace: &str, name: &str) -> Option<(f64, u64)> {
    self.pod_metrics.get(&format!("{namespace}/{name}")).copied()
  }

  // Navigation
  pub fn set_view(&mut self, view: CurrentView) {
    self.current_view = view;
    self.active_detail_tab = 0;
  }
}

impl Default for DockerState {
  fn default() -> Self {
    Self::new()
  }
}

// Enable event emission for reactive updates
impl EventEmitter<StateChanged> for DockerState {}

/// Global wrapper for `DockerState`
pub struct GlobalDockerState(pub Entity<DockerState>);

impl Global for GlobalDockerState {}

/// Initialize the global docker state
pub fn init_docker_state(cx: &mut App) -> Entity<DockerState> {
  let state = cx.new(|_cx| DockerState::new());
  cx.set_global(GlobalDockerState(state.clone()));
  state
}

/// Get the global docker state entity
pub fn docker_state(cx: &App) -> Entity<DockerState> {
  cx.global::<GlobalDockerState>().0.clone()
}

#[cfg(test)]
mod tests {
  use super::super::app_state::CurrentView;
  use super::*;

  #[test]
  fn test_docker_state_initialization() {
    let state = DockerState::new();

    assert!(state.containers.is_empty());
    assert!(state.images.is_empty());
    assert!(state.volumes.is_empty());
    assert!(state.networks.is_empty());
    assert!(state.machines.is_empty());
    assert!(state.active_machine.is_none());
    assert!(matches!(state.selection, Selection::None));
    assert!(state.is_loading);
    assert!(!state.k8s_available);
  }

  #[test]
  fn test_docker_state_load_states() {
    let state = DockerState::new();

    // All states should start as NotLoaded
    assert!(matches!(state.containers_state, LoadState::NotLoaded));
    assert!(matches!(state.images_state, LoadState::NotLoaded));
    assert!(matches!(state.volumes_state, LoadState::NotLoaded));
    assert!(matches!(state.networks_state, LoadState::NotLoaded));
    assert!(matches!(state.pods_state, LoadState::NotLoaded));
    assert!(matches!(state.services_state, LoadState::NotLoaded));
    assert!(matches!(state.deployments_state, LoadState::NotLoaded));
    assert!(matches!(state.machines_state, LoadState::NotLoaded));
  }

  #[test]
  fn test_docker_state_selection() {
    let mut state = DockerState::new();

    // Initial selection is None
    assert!(matches!(state.selection, Selection::None));

    // Set volume selection
    state.set_selection(Selection::Volume("my-volume".to_string()));
    assert!(matches!(state.selection, Selection::Volume(_)));
    if let Selection::Volume(ref name) = state.selection {
      assert_eq!(name, "my-volume");
    }

    // Set network selection
    state.set_selection(Selection::Network("network-123".to_string()));
    assert!(matches!(state.selection, Selection::Network(_)));

    // Set machine selection (Host)
    state.set_selection(Selection::Machine(MachineId::Host));
    assert!(matches!(state.selection, Selection::Machine(MachineId::Host)));

    // Set machine selection (Colima)
    state.set_selection(Selection::Machine(MachineId::Colima("default".to_string())));
    assert!(matches!(state.selection, Selection::Machine(MachineId::Colima(_))));

    // Set pod selection
    state.set_selection(Selection::Pod {
      name: "my-pod".to_string(),
      namespace: "default".to_string(),
    });
    assert!(matches!(state.selection, Selection::Pod { .. }));

    // Clear selection
    state.set_selection(Selection::None);
    assert!(matches!(state.selection, Selection::None));
  }

  #[test]
  fn test_docker_state_kubernetes() {
    let mut state = DockerState::new();

    // Initially k8s should not be available
    assert!(!state.k8s_available);
    assert!(state.k8s_error.is_none());

    // Set k8s as available
    state.set_k8s_available(true);
    assert!(state.k8s_available);
    assert!(state.k8s_error.is_none());

    // Set k8s error - should mark as unavailable
    state.set_k8s_error(Some("Connection refused".to_string()));
    assert!(!state.k8s_available);
    assert_eq!(state.k8s_error, Some("Connection refused".to_string()));

    // Clear error by setting available
    state.set_k8s_available(true);
    assert!(state.k8s_available);
    assert!(state.k8s_error.is_none());
  }

  #[test]
  fn test_docker_state_namespaces() {
    let mut state = DockerState::new();

    // Default selection is "all" — broad view across every namespace
    // including kube-system. The "Show only default namespace" toggle
    // narrows it. Same default that ships in `AppSettings`.
    assert_eq!(state.selected_namespace, "all");
    assert_eq!(state.namespaces, vec!["default".to_string()]);

    // Set namespaces
    let names = ["default", "kube-system", "production"];
    let listed = names.map(|name| NamespaceInfo {
      name: name.to_string(),
      status: "Active".to_string(),
      age: dockside_core::kubernetes::Age::default(),
      labels: std::collections::HashMap::new(),
    });
    state.set_namespaces(listed.to_vec());
    assert_eq!(state.namespaces, names);
    assert_eq!(state.namespace_list.len(), 3);

    // Change selected namespace
    state.set_selected_namespace("production".to_string());
    assert_eq!(state.selected_namespace, "production");
  }

  #[test]
  fn test_docker_state_view_navigation() {
    let mut state = DockerState::new();

    // Set different views
    state.set_view(CurrentView::Containers);
    assert!(matches!(state.current_view, CurrentView::Containers));
    assert_eq!(state.active_detail_tab, 0); // Tab resets on view change

    state.active_detail_tab = 2;
    state.set_view(CurrentView::Images);
    assert!(matches!(state.current_view, CurrentView::Images));
    assert_eq!(state.active_detail_tab, 0); // Tab resets
  }

  #[test]
  fn test_load_state_enum() {
    let not_loaded = LoadState::NotLoaded;
    let loading = LoadState::Loading;
    let loaded = LoadState::Loaded;
    let error = LoadState::Error("Test error".to_string());

    assert!(matches!(not_loaded, LoadState::NotLoaded));
    assert!(matches!(loading, LoadState::Loading));
    assert!(matches!(loaded, LoadState::Loaded));
    assert!(matches!(error, LoadState::Error(_)));
  }

  #[test]
  fn test_machine_detail_tab() {
    assert_eq!(MachineDetailTab::ALL.len(), 7);
    assert_eq!(MachineDetailTab::Info.label(), "Info");
    assert_eq!(MachineDetailTab::Config.label(), "Config");
    assert_eq!(MachineDetailTab::Stats.label(), "Stats");
    assert_eq!(MachineDetailTab::Processes.label(), "Processes");
    assert_eq!(MachineDetailTab::Logs.label(), "Logs");
    assert_eq!(MachineDetailTab::Terminal.label(), "Terminal");
    assert_eq!(MachineDetailTab::Files.label(), "Files");
  }
}
