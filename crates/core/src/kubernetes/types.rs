use super::object::{Age, PodSelector};
use std::collections::HashMap;

use k8s_openapi::api::core::v1::{ContainerStatus, Pod};

/// Pod status enum
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PodPhase {
  Running,
  Pending,
  Succeeded,
  Failed,
  #[default]
  Unknown,
}

impl From<&str> for PodPhase {
  fn from(s: &str) -> Self {
    match s {
      "Running" => PodPhase::Running,
      "Pending" => PodPhase::Pending,
      "Succeeded" => PodPhase::Succeeded,
      "Failed" => PodPhase::Failed,
      _ => PodPhase::Unknown,
    }
  }
}

impl PodPhase {
  pub fn is_running(self) -> bool {
    matches!(self, PodPhase::Running)
  }

  pub fn is_pending(self) -> bool {
    matches!(self, PodPhase::Pending)
  }
}

impl std::fmt::Display for PodPhase {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      PodPhase::Running => write!(f, "Running"),
      PodPhase::Pending => write!(f, "Pending"),
      PodPhase::Succeeded => write!(f, "Succeeded"),
      PodPhase::Failed => write!(f, "Failed"),
      PodPhase::Unknown => write!(f, "Unknown"),
    }
  }
}

/// A single kubeconfig context entry. Mirrors `kubectl config get-contexts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KubeContextInfo {
  pub name: String,
  pub cluster: String,
  pub user: String,
  /// Default namespace declared on the context, if any.
  pub namespace: Option<String>,
  /// API server URL resolved from the referenced cluster.
  pub server: String,
  /// True for the kubeconfig's `current-context`.
  pub is_current: bool,
  /// Absolute path of the kubeconfig file defining this context.
  pub origin: String,
}

/// Container info within a pod
#[derive(Debug, Clone)]
pub struct PodContainer {
  pub name: String,
  pub image: String,
  pub ready: bool,
  pub restart_count: i32,
}

impl PodContainer {
  pub fn from_status(status: &ContainerStatus) -> Self {
    Self {
      name: status.name.clone(),
      image: status.image.clone(),
      ready: status.ready,
      restart_count: status.restart_count,
    }
  }
}

/// Pod information
#[derive(Debug, Clone)]
pub struct PodInfo {
  pub name: String,
  pub namespace: String,
  pub phase: PodPhase,
  /// What `kubectl get pods` shows: the reason a container is stuck when there
  /// is one, otherwise the phase.
  pub status: String,
  pub ready: String,
  pub restarts: i32,
  pub age: Age,
  pub node: Option<String>,
  pub ip: Option<String>,
  pub containers: Vec<PodContainer>,
  /// Every container with logs, init containers last.
  pub log_sources: Vec<String>,
  pub labels: HashMap<String, String>,
  /// Names of PVCs claimed by this pod's volumes.
  pub pvc_claims: Vec<String>,
}

/// Summarize a pod the way `kubectl` does. The phase alone hides crash loops:
/// a pod whose container keeps dying still reports `Running`.
fn pod_status(pod: &Pod) -> String {
  if pod.metadata.deletion_timestamp.is_some() {
    return "Terminating".into();
  }
  let Some(status) = &pod.status else {
    return "Unknown".into();
  };
  if let Some(reason) = &status.reason {
    return reason.clone();
  }
  let init_reason = status
    .init_container_statuses
    .iter()
    .flatten()
    .find_map(container_problem)
    .map(|reason| format!("Init:{reason}"));
  let reason = init_reason.or_else(|| status.container_statuses.iter().flatten().find_map(container_problem));
  if let Some(reason) = reason {
    return reason;
  }
  let phase = status.phase.clone().unwrap_or_else(|| "Unknown".into());
  match phase.as_str() {
    "Succeeded" => "Completed".into(),
    "Running"
      if status
        .container_statuses
        .iter()
        .flatten()
        .any(|c| !c.ready && c.state.as_ref().is_some_and(|s| s.running.is_some())) =>
    {
      "Not ready".into()
    }
    _ => phase,
  }
}

/// Why a container isn't running, if it should be.
fn container_problem(status: &ContainerStatus) -> Option<String> {
  let state = status.state.as_ref()?;
  if let Some(reason) = state.waiting.as_ref().and_then(|waiting| waiting.reason.clone()) {
    return Some(reason);
  }
  let terminated = state.terminated.as_ref()?;
  if terminated.exit_code == 0 {
    return None;
  }
  Some(terminated.reason.clone().unwrap_or_else(|| "Error".into()))
}

impl PodInfo {
  pub fn from_pod(pod: &Pod) -> Self {
    let metadata = &pod.metadata;
    let spec = pod.spec.as_ref();
    let status = pod.status.as_ref();

    let name = metadata.name.clone().unwrap_or_default();
    let namespace = metadata.namespace.clone().unwrap_or_else(|| "default".to_string());
    let labels: HashMap<String, String> = metadata.labels.clone().unwrap_or_default().into_iter().collect();
    let creation_timestamp = metadata.creation_timestamp.as_ref().map(|t| t.0);

    let phase = status
      .and_then(|s| s.phase.as_ref())
      .map(|p| PodPhase::from(p.as_str()))
      .unwrap_or_default();

    let node = spec.and_then(|s| s.node_name.clone());
    let ip = status.and_then(|s| s.pod_ip.clone());

    // Get container statuses
    let container_statuses: Vec<PodContainer> = status
      .and_then(|s| s.container_statuses.as_ref())
      .map(|cs| cs.iter().map(PodContainer::from_status).collect())
      .unwrap_or_default();

    // Calculate ready string (e.g., "1/2")
    let ready_count = container_statuses.iter().filter(|c| c.ready).count();
    let total_count = container_statuses.len();
    let ready = format!("{ready_count}/{total_count}");

    // Calculate total restarts
    let restarts = container_statuses.iter().map(|c| c.restart_count).sum();

    // Calculate age
    let age = Age::since(creation_timestamp);

    let pvc_claims: Vec<String> = spec
      .and_then(|s| s.volumes.as_ref())
      .map(|vols| {
        vols
          .iter()
          .filter_map(|v| v.persistent_volume_claim.as_ref().map(|pvc| pvc.claim_name.clone()))
          .collect()
      })
      .unwrap_or_default();

    let log_sources = spec
      .into_iter()
      .flat_map(|s| s.containers.iter().chain(s.init_containers.iter().flatten()))
      .map(|c| c.name.clone())
      .collect();

    Self {
      log_sources,
      status: pod_status(pod),
      name,
      namespace,
      phase,
      ready,
      restarts,
      age,
      node,
      ip,
      containers: container_statuses,
      labels,
      pvc_claims,
    }
  }
}

/// Namespace info
#[derive(Debug, Clone)]
pub struct NamespaceInfo {
  pub name: String,
  /// `Active`, or `Terminating` while its contents are being deleted.
  pub status: String,
  pub age: Age,
  pub labels: HashMap<String, String>,
}

// ============================================================================
// Service Types
// ============================================================================

/// Service port information
#[derive(Debug, Clone)]
pub struct ServicePortInfo {
  pub name: Option<String>,
  pub protocol: String,
  pub port: i32,
  pub target_port: String,
  pub node_port: Option<i32>,
}

/// Service information
#[derive(Debug, Clone)]
pub struct ServiceInfo {
  pub name: String,
  pub namespace: String,
  pub service_type: String,
  pub cluster_ip: Option<String>,
  pub external_ips: Vec<String>,
  pub ports: Vec<ServicePortInfo>,
  pub selector: HashMap<String, String>,
  pub pods: PodSelector,
  pub age: Age,
  pub labels: HashMap<String, String>,
}

impl ServiceInfo {
  pub fn from_service(svc: &k8s_openapi::api::core::v1::Service) -> Self {
    let metadata = &svc.metadata;
    let spec = svc.spec.as_ref();

    let name = metadata.name.clone().unwrap_or_default();
    let namespace = metadata.namespace.clone().unwrap_or_else(|| "default".to_string());
    let labels: HashMap<String, String> = metadata.labels.clone().unwrap_or_default().into_iter().collect();
    let creation_timestamp = metadata.creation_timestamp.as_ref().map(|t| t.0);

    let service_type = spec
      .and_then(|s| s.type_.clone())
      .unwrap_or_else(|| "ClusterIP".to_string());

    let cluster_ip = spec.and_then(|s| s.cluster_ip.clone());

    let external_ips = spec.and_then(|s| s.external_ips.clone()).unwrap_or_default();

    let ports: Vec<ServicePortInfo> = spec
      .and_then(|s| s.ports.as_ref())
      .map(|ports| {
        ports
          .iter()
          .map(|p| ServicePortInfo {
            name: p.name.clone(),
            protocol: p.protocol.clone().unwrap_or_else(|| "TCP".to_string()),
            port: p.port,
            target_port: p.target_port.as_ref().map_or_else(
              || p.port.to_string(),
              |tp| match tp {
                k8s_openapi::apimachinery::pkg::util::intstr::IntOrString::Int(i) => i.to_string(),
                k8s_openapi::apimachinery::pkg::util::intstr::IntOrString::String(s) => s.clone(),
              },
            ),
            node_port: p.node_port,
          })
          .collect()
      })
      .unwrap_or_default();

    let selector: HashMap<String, String> = spec
      .and_then(|s| s.selector.clone())
      .unwrap_or_default()
      .into_iter()
      .collect();

    let age = Age::since(creation_timestamp);

    let pods = PodSelector::matching(&spec.and_then(|s| s.selector.clone()).unwrap_or_default());

    Self {
      name,
      namespace,
      service_type,
      cluster_ip,
      external_ips,
      ports,
      selector,
      pods,
      age,
      labels,
    }
  }

  /// Format ports for display (e.g., "80:8080/TCP, 443:8443/TCP")
  pub fn ports_display(&self) -> String {
    self
      .ports
      .iter()
      .map(|p| {
        if let Some(np) = p.node_port {
          format!("{}:{}/{}", p.port, np, p.protocol)
        } else {
          format!("{}:{}/{}", p.port, p.target_port, p.protocol)
        }
      })
      .collect::<Vec<_>>()
      .join(", ")
  }
}

// ============================================================================
// Deployment Types
// ============================================================================

/// Deployment information
#[derive(Debug, Clone)]
pub struct DeploymentInfo {
  pub name: String,
  pub namespace: String,
  pub replicas: i32,
  pub ready_replicas: i32,
  pub updated_replicas: i32,
  pub available_replicas: i32,
  pub age: Age,
  pub selector: PodSelector,
  pub labels: HashMap<String, String>,
  pub images: Vec<String>,
}

impl DeploymentInfo {
  pub fn from_deployment(dep: &k8s_openapi::api::apps::v1::Deployment) -> Self {
    let metadata = &dep.metadata;
    let spec = dep.spec.as_ref();
    let status = dep.status.as_ref();

    let name = metadata.name.clone().unwrap_or_default();
    let namespace = metadata.namespace.clone().unwrap_or_else(|| "default".to_string());
    let labels: HashMap<String, String> = metadata.labels.clone().unwrap_or_default().into_iter().collect();
    let creation_timestamp = metadata.creation_timestamp.as_ref().map(|t| t.0);

    let replicas = spec.and_then(|s| s.replicas).unwrap_or(0);
    let ready_replicas = status.and_then(|s| s.ready_replicas).unwrap_or(0);
    let updated_replicas = status.and_then(|s| s.updated_replicas).unwrap_or(0);
    let available_replicas = status.and_then(|s| s.available_replicas).unwrap_or(0);

    // Extract container images from pod template
    let images: Vec<String> = spec
      .and_then(|s| s.template.spec.as_ref())
      .map(|pod_spec| pod_spec.containers.iter().filter_map(|c| c.image.clone()).collect())
      .unwrap_or_default();

    let age = Age::since(creation_timestamp);

    let selector = PodSelector::new(dep.spec.as_ref().map(|s| &s.selector));
    Self {
      name,
      namespace,
      replicas,
      ready_replicas,
      updated_replicas,
      available_replicas,
      age,
      selector,
      labels,
      images,
    }
  }

  /// Get ready status string (e.g., "2/3")
  pub fn ready_display(&self) -> String {
    format!("{}/{}", self.ready_replicas, self.replicas)
  }
}

// ============================================================================
// StatefulSet + DaemonSet Types
// ============================================================================

#[derive(Debug, Clone)]
pub struct StatefulSetInfo {
  pub name: String,
  pub namespace: String,
  pub replicas: i32,
  pub ready_replicas: i32,
  pub age: Age,
  pub selector: PodSelector,
  pub labels: HashMap<String, String>,
  pub images: Vec<String>,
}

impl StatefulSetInfo {
  pub fn from_statefulset(s: &k8s_openapi::api::apps::v1::StatefulSet) -> Self {
    let metadata = &s.metadata;
    let spec = s.spec.as_ref();
    let status = s.status.as_ref();

    let name = metadata.name.clone().unwrap_or_default();
    let namespace = metadata.namespace.clone().unwrap_or_else(|| "default".to_string());
    let labels: HashMap<String, String> = metadata.labels.clone().unwrap_or_default().into_iter().collect();
    let creation_timestamp = metadata.creation_timestamp.as_ref().map(|t| t.0);

    let replicas = spec.and_then(|s| s.replicas).unwrap_or(0);
    let ready_replicas = status.and_then(|s| s.ready_replicas).unwrap_or(0);
    let images: Vec<String> = spec
      .and_then(|s| s.template.spec.as_ref())
      .map(|pod_spec| pod_spec.containers.iter().filter_map(|c| c.image.clone()).collect())
      .unwrap_or_default();
    let age = Age::since(creation_timestamp);

    let selector = PodSelector::new(s.spec.as_ref().map(|s| &s.selector));
    Self {
      name,
      namespace,
      replicas,
      ready_replicas,
      age,
      selector,
      labels,
      images,
    }
  }

  pub fn ready_display(&self) -> String {
    format!("{}/{}", self.ready_replicas, self.replicas)
  }
}

#[derive(Debug, Clone)]
pub struct DaemonSetInfo {
  pub name: String,
  pub namespace: String,
  pub desired: i32,
  pub current: i32,
  pub ready: i32,
  pub age: Age,
  pub selector: PodSelector,
  pub labels: HashMap<String, String>,
  pub images: Vec<String>,
}

impl DaemonSetInfo {
  pub fn from_daemonset(d: &k8s_openapi::api::apps::v1::DaemonSet) -> Self {
    let metadata = &d.metadata;
    let spec = d.spec.as_ref();
    let status = d.status.as_ref();

    let name = metadata.name.clone().unwrap_or_default();
    let namespace = metadata.namespace.clone().unwrap_or_else(|| "default".to_string());
    let labels: HashMap<String, String> = metadata.labels.clone().unwrap_or_default().into_iter().collect();
    let creation_timestamp = metadata.creation_timestamp.as_ref().map(|t| t.0);

    let desired = status.map_or(0, |s| s.desired_number_scheduled);
    let current = status.map_or(0, |s| s.current_number_scheduled);
    let ready = status.map_or(0, |s| s.number_ready);
    let images: Vec<String> = spec
      .and_then(|s| s.template.spec.as_ref())
      .map(|pod_spec| pod_spec.containers.iter().filter_map(|c| c.image.clone()).collect())
      .unwrap_or_default();
    let age = Age::since(creation_timestamp);

    let selector = PodSelector::new(d.spec.as_ref().map(|s| &s.selector));
    Self {
      name,
      namespace,
      desired,
      current,
      ready,
      age,
      selector,
      labels,
      images,
    }
  }

  pub fn ready_display(&self) -> String {
    format!("{}/{}", self.ready, self.desired)
  }
}

// ============================================================================
// Cluster Overview Types (Node + Event)
// ============================================================================

/// A single `node.status.conditions[]` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeCondition {
  pub type_: String,
  pub status: String,
  pub reason: String,
  pub message: String,
  pub last_transition: String,
}

/// A scheduling taint (`spec.taints[]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeTaint {
  pub key: String,
  pub value: String,
  pub effect: String,
}

impl NodeTaint {
  /// Render as `key=value:Effect` (or `key:Effect` when value is empty),
  /// matching `kubectl` taint syntax.
  pub fn display(&self) -> String {
    if self.value.is_empty() {
      format!("{}:{}", self.key, self.effect)
    } else {
      format!("{}={}:{}", self.key, self.value, self.effect)
    }
  }
}

#[derive(Debug, Clone)]
pub struct NodeInfo {
  pub name: String,
  pub status: String,
  pub roles: Vec<String>,
  pub version: String,
  pub os: String,
  pub arch: String,
  pub kernel_version: String,
  pub container_runtime: String,
  pub internal_ip: Option<String>,
  pub age: Age,
  /// Allocatable CPU (cores).
  pub cpu_allocatable: String,
  /// Allocatable memory (bytes/IEC string).
  pub mem_allocatable: String,
  /// Total CPU capacity.
  pub cpu_capacity: String,
  /// Total memory capacity.
  pub mem_capacity: String,
  /// Schedulable pod slots.
  pub pods_allocatable: String,
  /// Total pod capacity.
  pub pods_capacity: String,
  /// First `spec.podCIDR`, if assigned.
  pub pod_cidr: Option<String>,
  pub conditions: Vec<NodeCondition>,
  pub taints: Vec<NodeTaint>,
  /// All labels, sorted by key. Reserved (`*kubernetes.io/*`) labels are
  /// kept here too; the UI marks them read-only.
  pub labels: Vec<(String, String)>,
  /// `true` when the node is cordoned (`spec.unschedulable`).
  pub unschedulable: bool,
}

/// Label keys Kubernetes manages itself — surfaced read-only in the UI
/// because the API server rejects most writes to them (422).
#[must_use]
pub fn is_reserved_node_label(key: &str) -> bool {
  key == "kubernetes.io"
    || key == "k8s.io"
    || key.starts_with("kubernetes.io/")
    || key.starts_with("k8s.io/")
    || key.starts_with("node.kubernetes.io/")
    || key.starts_with("node-role.kubernetes.io/")
    || key.contains(".kubernetes.io/")
    || key.contains(".k8s.io/")
}

impl NodeInfo {
  pub fn from_node(n: &k8s_openapi::api::core::v1::Node) -> Self {
    let metadata = &n.metadata;
    let status = n.status.as_ref();
    let name = metadata.name.clone().unwrap_or_default();
    let creation_timestamp = metadata.creation_timestamp.as_ref().map(|t| t.0);

    let conditions = status.and_then(|s| s.conditions.as_ref());
    let ready = conditions.is_some_and(|c| {
      c.iter()
        .find(|c| c.type_ == "Ready")
        .is_some_and(|c| c.status == "True")
    });
    let status_str = if ready {
      "Ready".to_string()
    } else {
      "NotReady".to_string()
    };

    let roles: Vec<String> = metadata
      .labels
      .as_ref()
      .map(|labels| {
        labels
          .keys()
          .filter_map(|k| k.strip_prefix("node-role.kubernetes.io/"))
          .map(ToString::to_string)
          .collect()
      })
      .unwrap_or_default();

    let node_info = status.and_then(|s| s.node_info.as_ref());
    let version = node_info.map(|ni| ni.kubelet_version.clone()).unwrap_or_default();
    let os = node_info.map(|ni| ni.operating_system.clone()).unwrap_or_default();
    let arch = node_info.map(|ni| ni.architecture.clone()).unwrap_or_default();

    let internal_ip = status.and_then(|s| s.addresses.as_ref()).and_then(|addrs| {
      addrs
        .iter()
        .find(|a| a.type_ == "InternalIP")
        .map(|a| a.address.clone())
    });

    let alloc = status.and_then(|s| s.allocatable.as_ref());
    let cap = status.and_then(|s| s.capacity.as_ref());
    let q =
      |m: Option<&std::collections::BTreeMap<String, k8s_openapi::apimachinery::pkg::api::resource::Quantity>>,
       k: &str| { m.and_then(|a| a.get(k)).map(|q| q.0.clone()).unwrap_or_default() };
    let cpu_allocatable = q(alloc, "cpu");
    let mem_allocatable = q(alloc, "memory");
    let pods_allocatable = q(alloc, "pods");
    let cpu_capacity = q(cap, "cpu");
    let mem_capacity = q(cap, "memory");
    let pods_capacity = q(cap, "pods");

    let kernel_version = node_info.map(|ni| ni.kernel_version.clone()).unwrap_or_default();
    let container_runtime = node_info
      .map(|ni| ni.container_runtime_version.clone())
      .unwrap_or_default();

    let pod_cidr = n.spec.as_ref().and_then(|s| s.pod_cidr.clone());

    let conditions: Vec<NodeCondition> = conditions
      .map(|cs| {
        cs.iter()
          .map(|c| NodeCondition {
            type_: c.type_.clone(),
            status: c.status.clone(),
            reason: c.reason.clone().unwrap_or_default(),
            message: c.message.clone().unwrap_or_default(),
            last_transition: c
              .last_transition_time
              .as_ref()
              .map(|t| t.0.to_string())
              .unwrap_or_default(),
          })
          .collect()
      })
      .unwrap_or_default();

    let taints: Vec<NodeTaint> = n
      .spec
      .as_ref()
      .and_then(|s| s.taints.as_ref())
      .map(|ts| {
        ts.iter()
          .map(|t| NodeTaint {
            key: t.key.clone(),
            value: t.value.clone().unwrap_or_default(),
            effect: t.effect.clone(),
          })
          .collect()
      })
      .unwrap_or_default();

    let mut labels: Vec<(String, String)> = metadata
      .labels
      .as_ref()
      .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
      .unwrap_or_default();
    labels.sort_by(|a, b| a.0.cmp(&b.0));

    let age = Age::since(creation_timestamp);

    let unschedulable = n.spec.as_ref().and_then(|s| s.unschedulable).unwrap_or(false);

    Self {
      name,
      status: status_str,
      roles,
      version,
      os,
      arch,
      kernel_version,
      container_runtime,
      internal_ip,
      age,
      cpu_allocatable,
      mem_allocatable,
      cpu_capacity,
      mem_capacity,
      pods_allocatable,
      pods_capacity,
      pod_cidr,
      conditions,
      taints,
      labels,
      unschedulable,
    }
  }
}

#[derive(Debug, Clone)]
pub struct EventInfo {
  /// Stays the same while the event repeats.
  pub id: String,
  pub namespace: String,
  pub event_type: String,
  pub reason: String,
  pub object_kind: String,
  pub object_name: String,
  pub message: String,
  pub count: i32,
  pub age: Age,
}

impl EventInfo {
  pub fn from_event(ev: &k8s_openapi::api::core::v1::Event) -> Self {
    let metadata = &ev.metadata;
    let namespace = metadata.namespace.clone().unwrap_or_default();
    let event_type = ev.type_.clone().unwrap_or_default();
    let reason = ev.reason.clone().unwrap_or_default();
    let object_kind = ev.involved_object.kind.clone().unwrap_or_default();
    let object_name = ev.involved_object.name.clone().unwrap_or_default();
    let message = ev.message.clone().unwrap_or_default();
    let count = ev.count.unwrap_or(1);
    // Prefer last_timestamp; fall back to event_time then creation.
    let when = ev
      .last_timestamp
      .as_ref()
      .map(|t| t.0)
      .or_else(|| ev.event_time.as_ref().map(|t| t.0))
      .or_else(|| metadata.creation_timestamp.as_ref().map(|t| t.0));
    let age = Age::since(when);

    let id = metadata
      .uid
      .clone()
      .or_else(|| metadata.name.clone())
      .unwrap_or_default();

    Self {
      id,
      namespace,
      event_type,
      reason,
      object_kind,
      object_name,
      message,
      count,
      age,
    }
  }
}

// ============================================================================
// Ingress + PVC Types
// ============================================================================

#[derive(Debug, Clone)]
pub struct IngressInfo {
  pub name: String,
  pub namespace: String,
  pub class_name: Option<String>,
  pub hosts: Vec<String>,
  pub addresses: Vec<String>,
  pub age: Age,
  pub labels: HashMap<String, String>,
}

impl IngressInfo {
  pub fn from_ingress(ing: &k8s_openapi::api::networking::v1::Ingress) -> Self {
    let metadata = &ing.metadata;
    let spec = ing.spec.as_ref();
    let status = ing.status.as_ref();

    let name = metadata.name.clone().unwrap_or_default();
    let namespace = metadata.namespace.clone().unwrap_or_else(|| "default".to_string());
    let labels: HashMap<String, String> = metadata.labels.clone().unwrap_or_default().into_iter().collect();
    let creation_timestamp = metadata.creation_timestamp.as_ref().map(|t| t.0);

    let class_name = spec.and_then(|s| s.ingress_class_name.clone());
    let hosts: Vec<String> = spec
      .and_then(|s| s.rules.as_ref())
      .map(|rules| rules.iter().filter_map(|r| r.host.clone()).collect())
      .unwrap_or_default();
    let addresses: Vec<String> = status
      .and_then(|s| s.load_balancer.as_ref())
      .and_then(|lb| lb.ingress.as_ref())
      .map(|ings| {
        ings
          .iter()
          .filter_map(|i| i.hostname.clone().or_else(|| i.ip.clone()))
          .collect()
      })
      .unwrap_or_default();
    let age = Age::since(creation_timestamp);

    Self {
      name,
      namespace,
      class_name,
      hosts,
      addresses,
      age,
      labels,
    }
  }
}

#[derive(Debug, Clone)]
pub struct PvcInfo {
  pub name: String,
  pub namespace: String,
  pub status: String,
  pub volume_name: Option<String>,
  pub capacity: String,
  pub access_modes: Vec<String>,
  pub storage_class: Option<String>,
  pub age: Age,
  pub labels: HashMap<String, String>,
}

impl PvcInfo {
  pub fn from_pvc(pvc: &k8s_openapi::api::core::v1::PersistentVolumeClaim) -> Self {
    let metadata = &pvc.metadata;
    let spec = pvc.spec.as_ref();
    let status = pvc.status.as_ref();

    let name = metadata.name.clone().unwrap_or_default();
    let namespace = metadata.namespace.clone().unwrap_or_else(|| "default".to_string());
    let labels: HashMap<String, String> = metadata.labels.clone().unwrap_or_default().into_iter().collect();
    let creation_timestamp = metadata.creation_timestamp.as_ref().map(|t| t.0);

    let phase = status
      .and_then(|s| s.phase.clone())
      .unwrap_or_else(|| "Unknown".to_string());
    let volume_name = spec.and_then(|s| s.volume_name.clone());
    let capacity = status
      .and_then(|s| s.capacity.as_ref())
      .and_then(|cap| cap.get("storage"))
      .map(|q| q.0.clone())
      .unwrap_or_default();
    let access_modes = spec.and_then(|s| s.access_modes.clone()).unwrap_or_default();
    let storage_class = spec.and_then(|s| s.storage_class_name.clone());
    let age = Age::since(creation_timestamp);

    Self {
      name,
      namespace,
      status: phase,
      volume_name,
      capacity,
      access_modes,
      storage_class,
      age,
      labels,
    }
  }
}

// ============================================================================
// Job + CronJob Types
// ============================================================================

#[derive(Debug, Clone)]
pub struct JobInfo {
  pub name: String,
  pub namespace: String,
  pub completions: i32,
  pub succeeded: i32,
  /// Failed attempts. Kubernetes may still be retrying; see `gave_up`.
  pub failed: i32,
  pub gave_up: bool,
  pub duration: String,
  pub age: Age,
  pub selector: PodSelector,
  /// The cron job that created this run.
  pub cron_job: Option<String>,
  pub labels: HashMap<String, String>,
}

impl JobInfo {
  pub fn from_job(j: &k8s_openapi::api::batch::v1::Job) -> Self {
    let metadata = &j.metadata;
    let spec = j.spec.as_ref();
    let status = j.status.as_ref();

    let name = metadata.name.clone().unwrap_or_default();
    let namespace = metadata.namespace.clone().unwrap_or_else(|| "default".to_string());
    let labels: HashMap<String, String> = metadata.labels.clone().unwrap_or_default().into_iter().collect();
    let creation_timestamp = metadata.creation_timestamp.as_ref().map(|t| t.0);

    let completions = spec.and_then(|s| s.completions).unwrap_or(1);
    let succeeded = status.and_then(|s| s.succeeded).unwrap_or(0);
    let failed = status.and_then(|s| s.failed).unwrap_or(0);

    let failure = status
      .and_then(|s| s.conditions.as_ref())
      .into_iter()
      .flatten()
      .find(|condition| condition.type_ == "Failed" && condition.status == "True");
    let gave_up = failure.is_some();
    let finished = status
      .and_then(|s| s.completion_time.as_ref())
      .or_else(|| failure.and_then(|condition| condition.last_transition_time.as_ref()));

    let duration = match (
      status.and_then(|s| s.start_time.as_ref()).map(|t| t.0),
      finished.map(|t| t.0),
    ) {
      (Some(start), Some(end)) => {
        let secs = end.as_second() - start.as_second();
        format_seconds(secs)
      }
      (Some(start), None) => format!("running {}", Age::since(Some(start))),
      _ => "—".to_string(),
    };

    let age = Age::since(creation_timestamp);

    let selector = PodSelector::new(j.spec.as_ref().and_then(|s| s.selector.as_ref()));
    let cron_job = metadata
      .owner_references
      .iter()
      .flatten()
      .find(|owner| owner.kind == "CronJob")
      .map(|owner| owner.name.clone());
    Self {
      name,
      namespace,
      completions,
      succeeded,
      failed,
      gave_up,
      duration,
      age,
      selector,
      cron_job,
      labels,
    }
  }

  pub fn completions_display(&self) -> String {
    format!("{}/{}", self.succeeded, self.completions)
  }
}

#[derive(Debug, Clone)]
pub struct CronJobInfo {
  pub name: String,
  pub namespace: String,
  pub schedule: String,
  pub suspend: bool,
  pub active: i32,
  pub last_schedule: String,
  pub age: Age,
  pub labels: HashMap<String, String>,
}

impl CronJobInfo {
  pub fn from_cronjob(cj: &k8s_openapi::api::batch::v1::CronJob) -> Self {
    let metadata = &cj.metadata;
    let spec = cj.spec.as_ref();
    let status = cj.status.as_ref();

    let name = metadata.name.clone().unwrap_or_default();
    let namespace = metadata.namespace.clone().unwrap_or_else(|| "default".to_string());
    let labels: HashMap<String, String> = metadata.labels.clone().unwrap_or_default().into_iter().collect();
    let creation_timestamp = metadata.creation_timestamp.as_ref().map(|t| t.0);

    let schedule = spec.map(|s| s.schedule.clone()).unwrap_or_default();
    let suspend = spec.and_then(|s| s.suspend).unwrap_or(false);
    let active = i32::try_from(status.and_then(|s| s.active.as_ref()).map_or(0, Vec::len)).unwrap_or(0);
    let last_schedule = status
      .and_then(|s| s.last_schedule_time.as_ref())
      .map_or_else(|| "Never".to_string(), |t| Age::since(Some(t.0)).to_string());
    let age = Age::since(creation_timestamp);

    Self {
      name,
      namespace,
      schedule,
      suspend,
      active,
      last_schedule,
      age,
      labels,
    }
  }
}

fn format_seconds(secs: i64) -> String {
  if secs < 60 {
    format!("{secs}s")
  } else if secs < 3600 {
    format!("{}m{}s", secs / 60, secs % 60)
  } else {
    format!("{}h{}m", secs / 3600, (secs % 3600) / 60)
  }
}

// ============================================================================
// Secret + ConfigMap Types
// ============================================================================

#[derive(Debug, Clone)]
pub struct SecretInfo {
  pub name: String,
  pub namespace: String,
  pub secret_type: String,
  pub keys: Vec<String>,
  pub age: Age,
  pub labels: HashMap<String, String>,
}

impl SecretInfo {
  pub fn from_secret(s: &k8s_openapi::api::core::v1::Secret) -> Self {
    let metadata = &s.metadata;
    let name = metadata.name.clone().unwrap_or_default();
    let namespace = metadata.namespace.clone().unwrap_or_else(|| "default".to_string());
    let labels: HashMap<String, String> = metadata.labels.clone().unwrap_or_default().into_iter().collect();
    let creation_timestamp = metadata.creation_timestamp.as_ref().map(|t| t.0);
    let secret_type = s.type_.clone().unwrap_or_else(|| "Opaque".to_string());
    let mut keys: Vec<String> = s.data.as_ref().map(|d| d.keys().cloned().collect()).unwrap_or_default();
    if let Some(string_data) = s.string_data.as_ref() {
      keys.extend(string_data.keys().cloned());
    }
    keys.sort();
    keys.dedup();
    let age = Age::since(creation_timestamp);
    Self {
      name,
      namespace,
      secret_type,
      keys,
      age,
      labels,
    }
  }
}

#[derive(Debug, Clone)]
pub struct ConfigMapInfo {
  pub name: String,
  pub namespace: String,
  pub keys: Vec<String>,
  pub age: Age,
  pub labels: HashMap<String, String>,
}

impl ConfigMapInfo {
  pub fn from_configmap(cm: &k8s_openapi::api::core::v1::ConfigMap) -> Self {
    let metadata = &cm.metadata;
    let name = metadata.name.clone().unwrap_or_default();
    let namespace = metadata.namespace.clone().unwrap_or_else(|| "default".to_string());
    let labels: HashMap<String, String> = metadata.labels.clone().unwrap_or_default().into_iter().collect();
    let creation_timestamp = metadata.creation_timestamp.as_ref().map(|t| t.0);
    let mut keys: Vec<String> = cm
      .data
      .as_ref()
      .map(|d| d.keys().cloned().collect())
      .unwrap_or_default();
    if let Some(binary) = cm.binary_data.as_ref() {
      keys.extend(binary.keys().cloned());
    }
    keys.sort();
    keys.dedup();
    let age = Age::since(creation_timestamp);
    Self {
      name,
      namespace,
      keys,
      age,
      labels,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn test_pod_phase_from_str() {
    assert_eq!(PodPhase::from("Running"), PodPhase::Running);
    assert_eq!(PodPhase::from("Pending"), PodPhase::Pending);
    assert_eq!(PodPhase::from("Succeeded"), PodPhase::Succeeded);
    assert_eq!(PodPhase::from("Failed"), PodPhase::Failed);
    assert_eq!(PodPhase::from("Unknown"), PodPhase::Unknown);
    assert_eq!(PodPhase::from("invalid"), PodPhase::Unknown);
  }

  #[test]
  fn test_pod_phase_is_running() {
    assert!(PodPhase::Running.is_running());
    assert!(!PodPhase::Pending.is_running());
    assert!(!PodPhase::Succeeded.is_running());
    assert!(!PodPhase::Failed.is_running());
    assert!(!PodPhase::Unknown.is_running());
  }

  #[test]
  fn test_pod_phase_is_pending() {
    assert!(PodPhase::Pending.is_pending());
    assert!(!PodPhase::Running.is_pending());
    assert!(!PodPhase::Succeeded.is_pending());
    assert!(!PodPhase::Failed.is_pending());
  }

  #[test]
  fn test_pod_phase_display() {
    assert_eq!(format!("{}", PodPhase::Running), "Running");
    assert_eq!(format!("{}", PodPhase::Pending), "Pending");
    assert_eq!(format!("{}", PodPhase::Succeeded), "Succeeded");
    assert_eq!(format!("{}", PodPhase::Failed), "Failed");
    assert_eq!(format!("{}", PodPhase::Unknown), "Unknown");
  }

  #[test]
  fn test_pod_phase_default() {
    assert_eq!(PodPhase::default(), PodPhase::Unknown);
  }

  #[test]
  fn test_pod_container() {
    let container = PodContainer {
      name: "nginx".to_string(),
      image: "nginx:latest".to_string(),
      ready: true,
      restart_count: 0,
    };
    assert_eq!(container.name, "nginx");
    assert_eq!(container.image, "nginx:latest");
    assert!(container.ready);
    assert_eq!(container.restart_count, 0);
  }

  #[test]
  fn test_pod_info() {
    let pod = PodInfo {
      name: "my-pod".to_string(),
      namespace: "default".to_string(),
      phase: PodPhase::Running,
      status: String::new(),
      log_sources: vec![],
      ready: "1/1".to_string(),
      restarts: 0,
      age: Age::default(),
      node: Some("node-1".to_string()),
      ip: Some("10.0.0.1".to_string()),
      containers: vec![PodContainer {
        name: "nginx".to_string(),
        image: "nginx:latest".to_string(),
        ready: true,
        restart_count: 0,
      }],
      labels: HashMap::from([("app".to_string(), "nginx".to_string())]),
      pvc_claims: Vec::new(),
    };
    assert_eq!(pod.name, "my-pod");
    assert_eq!(pod.namespace, "default");
    assert!(pod.phase.is_running());
    assert_eq!(pod.containers.len(), 1);
    assert_eq!(pod.labels.get("app"), Some(&"nginx".to_string()));
  }

  #[test]
  fn test_namespace_info() {
    let ns = NamespaceInfo {
      name: "kube-system".to_string(),
      status: "Active".to_string(),
      age: Age::default(),
      labels: HashMap::new(),
    };
    assert_eq!(ns.name, "kube-system");
  }

  #[test]
  fn test_service_port_info() {
    let port = ServicePortInfo {
      name: Some("http".to_string()),
      protocol: "TCP".to_string(),
      port: 80,
      target_port: "8080".to_string(),
      node_port: Some(30080),
    };
    assert_eq!(port.name, Some("http".to_string()));
    assert_eq!(port.protocol, "TCP");
    assert_eq!(port.port, 80);
    assert_eq!(port.target_port, "8080");
    assert_eq!(port.node_port, Some(30080));
  }

  #[test]
  fn test_service_info_ports_display() {
    let svc = ServiceInfo {
      pods: PodSelector::default(),
      name: "my-service".to_string(),
      namespace: "default".to_string(),
      service_type: "NodePort".to_string(),
      cluster_ip: Some("10.96.0.1".to_string()),
      external_ips: vec![],
      ports: vec![
        ServicePortInfo {
          name: Some("http".to_string()),
          protocol: "TCP".to_string(),
          port: 80,
          target_port: "8080".to_string(),
          node_port: Some(30080),
        },
        ServicePortInfo {
          name: Some("https".to_string()),
          protocol: "TCP".to_string(),
          port: 443,
          target_port: "8443".to_string(),
          node_port: None,
        },
      ],
      selector: HashMap::from([("app".to_string(), "nginx".to_string())]),
      age: Age::default(),
      labels: HashMap::new(),
    };
    assert_eq!(svc.ports_display(), "80:30080/TCP, 443:8443/TCP");
  }

  #[test]
  fn test_service_info_ports_display_no_node_port() {
    let svc = ServiceInfo {
      pods: PodSelector::default(),
      name: "cluster-ip-svc".to_string(),
      namespace: "default".to_string(),
      service_type: "ClusterIP".to_string(),
      cluster_ip: Some("10.96.0.2".to_string()),
      external_ips: vec![],
      ports: vec![ServicePortInfo {
        name: None,
        protocol: "TCP".to_string(),
        port: 8080,
        target_port: "http".to_string(),
        node_port: None,
      }],
      selector: HashMap::new(),
      age: Age::default(),
      labels: HashMap::new(),
    };
    assert_eq!(svc.ports_display(), "8080:http/TCP");
  }

  #[test]
  fn test_deployment_info_ready_display() {
    let dep = DeploymentInfo {
      selector: PodSelector::default(),
      name: "my-deployment".to_string(),
      namespace: "default".to_string(),
      replicas: 3,
      ready_replicas: 2,
      updated_replicas: 3,
      available_replicas: 2,
      age: Age::default(),
      labels: HashMap::new(),
      images: vec!["nginx:latest".to_string()],
    };
    assert_eq!(dep.ready_display(), "2/3");
  }

  #[test]
  fn test_deployment_info_all_ready() {
    let dep = DeploymentInfo {
      selector: PodSelector::default(),
      name: "ready-deployment".to_string(),
      namespace: "default".to_string(),
      replicas: 5,
      ready_replicas: 5,
      updated_replicas: 5,
      available_replicas: 5,
      age: Age::default(),
      labels: HashMap::from([("app".to_string(), "web".to_string())]),
      images: vec!["app:v1".to_string(), "sidecar:v1".to_string()],
    };
    assert_eq!(dep.ready_display(), "5/5");
    assert_eq!(dep.images.len(), 2);
  }

  // Edge case tests

  #[test]
  fn test_pod_phase_case_sensitive() {
    // Unlike Docker ContainerState, Kubernetes PodPhase is case-sensitive
    // This documents the expected behavior
    assert_eq!(PodPhase::from("running"), PodPhase::Unknown); // lowercase
    assert_eq!(PodPhase::from("RUNNING"), PodPhase::Unknown); // uppercase
    assert_eq!(PodPhase::from("Running"), PodPhase::Running); // correct case
  }

  #[test]
  fn test_service_info_empty_ports() {
    let svc = ServiceInfo {
      pods: PodSelector::default(),
      name: "headless".to_string(),
      namespace: "default".to_string(),
      service_type: "ClusterIP".to_string(),
      cluster_ip: None, // Headless service
      external_ips: vec![],
      ports: vec![], // No ports defined
      selector: HashMap::new(),
      age: Age::default(),
      labels: HashMap::new(),
    };
    assert_eq!(svc.ports_display(), "");
  }

  #[test]
  fn test_deployment_zero_replicas() {
    // Scaled down deployment
    let dep = DeploymentInfo {
      selector: PodSelector::default(),
      name: "scaled-down".to_string(),
      namespace: "default".to_string(),
      replicas: 0,
      ready_replicas: 0,
      updated_replicas: 0,
      available_replicas: 0,
      age: Age::default(),
      labels: HashMap::new(),
      images: vec!["app:v1".to_string()],
    };
    assert_eq!(dep.ready_display(), "0/0");
  }

  #[test]
  fn test_pod_with_high_restart_count() {
    // CrashLoopBackOff scenario
    let container = PodContainer {
      name: "crashy".to_string(),
      image: "buggy:latest".to_string(),
      ready: false,
      restart_count: 100,
    };
    assert!(!container.ready);
    assert_eq!(container.restart_count, 100);
  }

  #[test]
  fn test_pod_multiple_containers() {
    // Sidecar pattern: multiple containers in one pod
    let pod = PodInfo {
      name: "multi-container".to_string(),
      namespace: "default".to_string(),
      phase: PodPhase::Running,
      status: String::new(),
      log_sources: vec![],
      ready: "2/3".to_string(), // One container not ready
      restarts: 5,
      age: Age::default(),
      node: Some("node-1".to_string()),
      ip: Some("10.0.0.5".to_string()),
      containers: vec![
        PodContainer {
          name: "main".to_string(),
          image: "app:v1".to_string(),
          ready: true,
          restart_count: 0,
        },
        PodContainer {
          name: "sidecar".to_string(),
          image: "envoy:v1".to_string(),
          ready: true,
          restart_count: 0,
        },
        PodContainer {
          name: "init-container".to_string(),
          image: "init:v1".to_string(),
          ready: false, // Not ready
          restart_count: 5,
        },
      ],
      labels: HashMap::new(),
      pvc_claims: Vec::new(),
    };
    assert_eq!(pod.containers.len(), 3);
    assert_eq!(pod.restarts, 5);
    assert!(pod.phase.is_running());
  }

  fn job(status: &serde_json::Value) -> JobInfo {
    let job = serde_json::json!({
      "metadata": { "name": "report", "namespace": "shop" },
      "spec": { "completions": 1, "template": {} },
      "status": status,
    });
    JobInfo::from_job(&serde_json::from_value(job).unwrap())
  }

  #[test]
  fn a_job_that_gave_up_has_a_duration() {
    let job = job(&serde_json::json!({
      "failed": 4,
      "startTime": "2026-12-01T02:00:00Z",
      "conditions": [{ "type": "Failed", "status": "True", "lastTransitionTime": "2026-12-01T02:05:00Z" }],
    }));
    assert!(job.gave_up);
    assert!(job.duration.starts_with("5m"), "{}", job.duration);
  }

  #[test]
  fn a_job_with_a_failed_attempt_is_still_running() {
    let job = job(&serde_json::json!({ "failed": 1, "active": 1, "startTime": "2026-12-01T02:00:00Z" }));
    assert!(!job.gave_up);
    assert!(job.duration.starts_with("running"), "{}", job.duration);
  }

  fn status_of(status: &serde_json::Value) -> String {
    let pod = serde_json::json!({ "metadata": { "name": "web" }, "status": status });
    pod_status(&serde_json::from_value(pod).unwrap())
  }

  #[test]
  fn pod_status_names_the_reason_a_container_is_stuck() {
    let container = |state: serde_json::Value| {
      serde_json::json!({
        "phase": "Running",
        "containerStatuses": [
          { "name": "web", "image": "", "imageID": "", "ready": false, "restartCount": 3, "state": state },
        ],
      })
    };
    let crash_loop = container(serde_json::json!({ "waiting": { "reason": "CrashLoopBackOff" } }));
    assert_eq!(status_of(&crash_loop), "CrashLoopBackOff");
    let killed = container(serde_json::json!({ "terminated": { "exitCode": 137, "reason": "OOMKilled" } }));
    assert_eq!(status_of(&killed), "OOMKilled");
    let probing = container(serde_json::json!({ "running": {} }));
    assert_eq!(status_of(&probing), "Not ready");
  }

  #[test]
  fn pod_status_falls_back_to_the_phase() {
    assert_eq!(status_of(&serde_json::json!({ "phase": "Pending" })), "Pending");
    assert_eq!(status_of(&serde_json::json!({ "phase": "Succeeded" })), "Completed");
    assert_eq!(
      status_of(&serde_json::json!({ "phase": "Failed", "reason": "Evicted" })),
      "Evicted"
    );
  }
}
