//! Tells which distribution a cluster is, and how it gets another node.

use crate::kubernetes::NodeInfo;

/// Detected cluster distribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Distro {
  K3s,
  K3d,
  Kubeadm,
  Eks,
  Gke,
  Aks,
  Kind,
  Minikube,
  Unknown,
}

impl Distro {
  pub fn label(self) -> &'static str {
    match self {
      Distro::K3s => "k3s",
      Distro::K3d => "k3d",
      Distro::Kubeadm => "kubeadm",
      Distro::Eks => "Amazon EKS",
      Distro::Gke => "Google GKE",
      Distro::Aks => "Azure AKS",
      Distro::Kind => "kind",
      Distro::Minikube => "minikube",
      Distro::Unknown => "Kubernetes",
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinStep {
  pub text: String,
  pub command: Option<String>,
}

fn step(text: &str) -> JoinStep {
  JoinStep {
    text: text.into(),
    command: None,
  }
}

fn run(text: &str, command: impl Into<String>) -> JoinStep {
  JoinStep {
    text: text.into(),
    command: Some(command.into()),
  }
}

/// How a cluster gets another node.
#[derive(Debug, Clone)]
pub struct JoinGuide {
  pub distro: Distro,
  pub title: String,
  pub steps: Vec<JoinStep>,
  /// Where a provider's console does it.
  pub console_url: Option<String>,
}

fn has_label_prefix(nodes: &[NodeInfo], prefix: &str) -> bool {
  nodes
    .iter()
    .any(|n| n.labels.iter().any(|(k, _)| k.starts_with(prefix) || k == prefix))
}

fn any_kubelet_contains(nodes: &[NodeInfo], needle: &str) -> bool {
  nodes.iter().any(|n| n.version.contains(needle))
}

fn any_node_name_contains(nodes: &[NodeInfo], needle: &str) -> bool {
  nodes.iter().any(|n| n.name.contains(needle))
}

/// Host of the API server URL (no scheme/port), for console links.
fn server_host(server: &str) -> String {
  url::Url::parse(server)
    .ok()
    .and_then(|u| u.host_str().map(ToString::to_string))
    .unwrap_or_else(|| server.to_string())
}

/// Detect the distro from node labels, kubelet version and API endpoint.
/// Cloud labels are definitive so they win; then k3s/k3d, kind, minikube,
/// and finally kubeadm as the generic self-managed fallback.
#[must_use]
pub fn detect(nodes: &[NodeInfo], server: &str) -> Distro {
  let host = server_host(server);

  if has_label_prefix(nodes, "eks.amazonaws.com/") || host.ends_with(".eks.amazonaws.com") {
    return Distro::Eks;
  }
  if has_label_prefix(nodes, "cloud.google.com/gke-") {
    return Distro::Gke;
  }
  if has_label_prefix(nodes, "kubernetes.azure.com/") {
    return Distro::Aks;
  }
  // k3d runs k3s inside Docker; node names are k3d-<cluster>-...
  if any_node_name_contains(nodes, "k3d-") {
    return Distro::K3d;
  }
  if any_kubelet_contains(nodes, "+k3s") || has_label_prefix(nodes, "k3s.io/") {
    return Distro::K3s;
  }
  if has_label_prefix(nodes, "minikube.k8s.io/") || any_node_name_contains(nodes, "minikube") {
    return Distro::Minikube;
  }
  if has_label_prefix(nodes, "kind.x-k8s.io/")
    || nodes
      .iter()
      .any(|n| n.name.ends_with("-control-plane") || n.name.ends_with("-worker"))
  {
    return Distro::Kind;
  }
  if has_label_prefix(nodes, "node-role.kubernetes.io/control-plane")
    || has_label_prefix(nodes, "node-role.kubernetes.io/master")
  {
    return Distro::Kubeadm;
  }
  Distro::Unknown
}

/// Build per-distro join guidance for the active cluster.
#[must_use]
pub fn join_guide(nodes: &[NodeInfo], server: &str) -> JoinGuide {
  let distro = detect(nodes, server);
  let host = server_host(server);
  let cluster_hint = nodes
    .iter()
    .find_map(|n| {
      n.labels
        .iter()
        .find(|(k, _)| k == "cloud.google.com/gke-nodepool" || k == "eks.amazonaws.com/nodegroup")
        .map(|(_, v)| v.clone())
    })
    .unwrap_or_default();

  // A tunnel's end on this computer means nothing to another.
  let is_local = host == "localhost" || host.starts_with("127.") || host == "[::1]";
  let seen_as = if is_local { "<server>" } else { &host };
  let (title, steps, console_url) = match distro {
    Distro::K3s => (
      "Add a node to this k3s cluster",
      vec![
        run(
          "On a server of the cluster, show the token:",
          "sudo cat /var/lib/rancher/k3s/server/node-token",
        ),
        run(
          "On the new machine, install k3s with it:",
          format!("curl -sfL https://get.k3s.io | K3S_URL=https://{seen_as}:6443 K3S_TOKEN=<token> sh -"),
        ),
        step("The node shows up here within half a minute."),
      ],
      None,
    ),
    Distro::K3d => (
      "Add a node to this k3d cluster",
      vec![run(
        "The nodes of k3d are containers on this computer:",
        "k3d node create extra --cluster <cluster> --role agent",
      )],
      None,
    ),
    Distro::Kubeadm => (
      "Add a node to this cluster",
      vec![
        run(
          "On a control plane node, make a command to join with:",
          "sudo kubeadm token create --print-join-command",
        ),
        step("On the new machine, run what it prints as root. It needs kubeadm and a container runtime."),
      ],
      None,
    ),
    Distro::Minikube => (
      "Add a node to minikube",
      vec![run("The nodes of minikube are on this computer:", "minikube node add")],
      None,
    ),
    Distro::Kind => (
      "Add a node to a kind cluster",
      vec![
        step("A kind cluster can't grow. Make another one, with the nodes it needs in its configuration."),
        run("Then create it:", "kind create cluster --config kind.yaml"),
      ],
      None,
    ),
    Distro::Eks => (
      "Scale this EKS cluster",
      vec![run(
        "AWS manages the nodes. Give their group another size:",
        format!(
          "eksctl scale nodegroup --cluster <cluster> --name {} --nodes <count>",
          if cluster_hint.is_empty() {
            "<group>"
          } else {
            &cluster_hint
          }
        ),
      )],
      Some("https://console.aws.amazon.com/eks/home#/clusters"),
    ),
    Distro::Gke => (
      "Scale this GKE cluster",
      vec![run(
        "Google Cloud manages the nodes. Give their pool another size:",
        format!(
          "gcloud container clusters resize <cluster> --node-pool {} --num-nodes <count>",
          if cluster_hint.is_empty() {
            "<pool>"
          } else {
            &cluster_hint
          }
        ),
      )],
      Some("https://console.cloud.google.com/kubernetes/list"),
    ),
    Distro::Aks => (
      "Scale this AKS cluster",
      vec![run(
        "Azure manages the nodes. Give their pool another size:",
        "az aks nodepool scale --resource-group <group> --cluster-name <cluster> --name <pool> --node-count <count>",
      )],
      Some(
        "https://portal.azure.com/#blade/HubsExtension/BrowseResource/resourceType/Microsoft.ContainerService%2FmanagedClusters",
      ),
    ),
    Distro::Unknown => (
      "Add a node",
      vec![
        step("Nothing tells how this cluster was made. If a provider manages it, add nodes in its console."),
        run(
          "If it was made with kubeadm, make a command on a control plane node and run it on the new machine:",
          "sudo kubeadm token create --print-join-command",
        ),
      ],
      None,
    ),
  };
  JoinGuide {
    distro,
    title: title.into(),
    steps,
    console_url: console_url.map(String::from),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn node(name: &str, version: &str, labels: &[(&str, &str)]) -> NodeInfo {
    NodeInfo {
      name: name.into(),
      status: "Ready".into(),
      roles: vec![],
      version: version.into(),
      os: "linux".into(),
      arch: "amd64".into(),
      kernel_version: String::new(),
      container_runtime: String::new(),
      internal_ip: None,
      age: super::super::Age::default(),
      cpu_allocatable: String::new(),
      mem_allocatable: String::new(),
      cpu_capacity: String::new(),
      mem_capacity: String::new(),
      pods_allocatable: String::new(),
      pods_capacity: String::new(),
      pod_cidr: None,
      conditions: vec![],
      taints: vec![],
      labels: labels
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect(),
      unschedulable: false,
    }
  }

  #[test]
  fn detects_k3s_by_kubelet() {
    let n = node("srv", "v1.30.2+k3s1", &[]);
    assert_eq!(detect(&[n], "https://10.0.0.1:6443"), Distro::K3s);
  }

  #[test]
  fn detects_eks_by_endpoint() {
    let n = node("ip-10-0-0-1", "v1.30.0", &[]);
    assert_eq!(detect(&[n], "https://ABC.gr7.us-east-1.eks.amazonaws.com"), Distro::Eks);
  }

  #[test]
  fn detects_gke_and_kubeadm_and_unknown() {
    let gke = node("gke-x", "v1.29.0", &[("cloud.google.com/gke-nodepool", "default")]);
    assert_eq!(detect(&[gke], "https://1.2.3.4"), Distro::Gke);

    let kubeadm = node("cp", "v1.30.0", &[("node-role.kubernetes.io/control-plane", "")]);
    assert_eq!(detect(&[kubeadm], "https://1.2.3.4:6443"), Distro::Kubeadm);

    let unknown = node("n", "v1.30.0", &[]);
    assert_eq!(detect(&[unknown], "https://1.2.3.4:6443"), Distro::Unknown);
  }

  #[test]
  fn guides_name_no_address_only_this_computer_knows() {
    let command = |server: &str| {
      let guide = join_guide(&[node("srv", "v1.30.2+k3s1", &[])], server);
      guide.steps[1].command.clone().unwrap()
    };
    assert!(command("https://127.0.0.1:6443").contains("https://<server>:6443"));
    assert!(command("https://10.0.0.1:6443").contains("https://10.0.0.1:6443"));
  }

  #[test]
  fn guide_has_command_for_known_distros() {
    let n = node("srv", "v1.30.2+k3s1", &[]);
    let g = join_guide(&[n], "https://10.0.0.1:6443");
    assert_eq!(g.distro, Distro::K3s);
    let commands = g.steps.iter().filter_map(|step| step.command.as_ref());
    assert!(commands.into_iter().any(|command| command.contains("get.k3s.io")));
  }
}
