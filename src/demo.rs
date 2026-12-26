//! Demo mode: fills every screen with made-up data and never contacts an
//! engine or a cluster. For screenshots and for working on the interface.
//!
//! `DOCKSIDE_DEMO=1 cargo run --features driver`

use std::collections::HashMap;

use dockside_core::colima::Machine;
use dockside_core::docker::{
  ContainerInfo, ContainerState, DockerHostInfo, ImageInfo, IpamConfig, IpamInfo, NetworkContainer, NetworkInfo,
  PortMapping, VolumeInfo, VolumeUsage,
};
use dockside_core::kubernetes::{
  Age, ConfigMapInfo, CronJobInfo, DaemonSetInfo, DeploymentInfo, IngressInfo, JobInfo, KubeContextInfo, NamespaceInfo,
  PodInfo, PvcInfo, SecretInfo, ServiceInfo, StatefulSetInfo,
};
use gpui_kit::App;
use jiff::{Timestamp, ToSpan};
use serde_json::{Value, json};

use crate::state::{LoadState, StateChanged, StoredObject, docker_state, settings_state};

pub fn is_active() -> bool {
  std::env::var_os("DOCKSIDE_DEMO").is_some()
}

fn ago(hours: i64) -> Timestamp {
  Timestamp::now()
    .checked_sub(hours.hours())
    .unwrap_or(Timestamp::UNIX_EPOCH)
}

/// A Kubernetes object with metadata filled in around `fields`.
fn object<T: StoredObject>(name: &str, namespace: &str, hours: i64, labels: &Value, mut fields: Value) -> T {
  let created = ago(hours).to_string();
  fields["metadata"] = json!({
    "name": name,
    "namespace": namespace,
    "creationTimestamp": created,
    "labels": labels,
    "ownerReferences": fields["owner"].take().as_array().cloned().unwrap_or_default(),
  });
  if let Some(fields) = fields.as_object_mut() {
    fields.remove("owner");
  }
  let api: T::Api = serde_json::from_value(fields).expect("demo fixtures are valid Kubernetes objects");
  T::from_api(&api)
}

fn store<T: StoredObject>(items: Vec<T>, cx: &mut App) {
  docker_state(cx).update(cx, |state, cx| {
    let (stored, load) = T::stored_mut(state);
    *stored = items;
    *load = LoadState::Loaded;
    cx.emit(StateChanged::ObjectsUpdated(T::KIND));
  });
}

fn template(app: &str, image: &str) -> Value {
  json!({ "metadata": { "labels": { "app": app } }, "spec": { "containers": [{ "name": app, "image": image }] } })
}

fn pod(name: &str, app: &str, phase: &str, ready: bool, restarts: i32, hours: i64) -> PodInfo {
  object(
    name,
    "shop",
    hours,
    &json!({ "app": app, "app.kubernetes.io/managed-by": "Helm" }),
    json!({
      "spec": { "nodeName": "worker-1", "containers": [{ "name": app, "image": format!("registry.example.com/{app}:2.4.1") }] },
      "status": {
        "phase": if phase == "CrashLoopBackOff" { "Running" } else { phase },
        "podIP": "10.42.0.17",
        "containerStatuses": [{
          "name": app, "image": format!("registry.example.com/{app}:2.4.1"), "imageID": "", "ready": ready, "restartCount": restarts,
          "state": match phase {
            "CrashLoopBackOff" => json!({ "waiting": { "reason": phase } }),
            "Failed" => json!({ "terminated": { "exitCode": 1, "reason": "Error" } }),
            "Pending" => json!({ "waiting": { "reason": "ContainerCreating" } }),
            _ => json!({ "running": {} }),
          },
        }],
      },
    }),
  )
}

fn load_cluster(cx: &mut App) {
  let helm = json!({ "app.kubernetes.io/managed-by": "Helm", "team": "storefront" });
  let none = json!({});

  store(
    vec![
      pod("web-7c9d8b6f5-2xkqp", "web", "Running", true, 0, 50),
      pod("web-7c9d8b6f5-9hzwt", "web", "Running", true, 2, 50),
      pod("checkout-0", "checkout", "Running", true, 0, 300),
      pod("checkout-1", "checkout", "Pending", false, 0, 1),
      pod("postgres-0", "postgres", "Running", true, 0, 900),
      pod("search-0", "search", "CrashLoopBackOff", false, 17, 40),
      pod("nightly-report-29384-x7k2p", "nightly-report", "Failed", false, 4, 9),
    ],
    cx,
  );
  let workload = |app: &str, image: &str, replicas: i32| json!({ "replicas": replicas, "serviceName": app, "selector": { "matchLabels": { "app": app } }, "template": template(app, image) });
  store::<DeploymentInfo>(
    vec![object(
      "web",
      "shop",
      900,
      &helm,
      json!({
        "spec": workload("web", "registry.example.com/web:2.4.1", 2),
        "status": { "replicas": 2, "readyReplicas": 2, "updatedReplicas": 2, "availableReplicas": 2 },
      }),
    )],
    cx,
  );
  store::<StatefulSetInfo>(
    vec![
      object(
        "checkout",
        "shop",
        300,
        &helm,
        json!({
          "spec": workload("checkout", "registry.example.com/checkout:1.19.0", 3), "status": { "replicas": 3, "readyReplicas": 1 },
        }),
      ),
      object(
        "postgres",
        "shop",
        900,
        &helm,
        json!({
          "spec": workload("postgres", "postgres:18-alpine", 1), "status": { "replicas": 1, "readyReplicas": 1 },
        }),
      ),
      object(
        "search",
        "shop",
        40,
        &helm,
        json!({
          "spec": workload("search", "opensearchproject/opensearch:3", 2), "status": { "replicas": 2 },
        }),
      ),
      object(
        "archive",
        "platform",
        2_400,
        &none,
        json!({
          "spec": workload("archive", "minio/minio:latest", 0), "status": { "replicas": 0 },
        }),
      ),
    ],
    cx,
  );
  store::<DaemonSetInfo>(
    vec![
      object(
        "node-exporter",
        "monitoring",
        2_000,
        &none,
        json!({
          "spec": { "selector": { "matchLabels": { "app": "node-exporter" } }, "template": template("node-exporter", "prom/node-exporter:v1.9.0") },
          "status": { "desiredNumberScheduled": 3, "currentNumberScheduled": 3, "numberReady": 3, "numberMisscheduled": 0 },
        }),
      ),
      object(
        "kube-proxy",
        "kube-system",
        5_000,
        &none,
        json!({
          "spec": { "selector": { "matchLabels": { "app": "kube-proxy" } }, "template": template("kube-proxy", "registry.k8s.io/kube-proxy:v1.36.1") },
          "status": { "desiredNumberScheduled": 3, "currentNumberScheduled": 3, "numberReady": 2, "numberMisscheduled": 0 },
        }),
      ),
    ],
    cx,
  );
  let job_spec = |app: &str| json!({ "completions": 1, "selector": { "matchLabels": { "app": app } }, "template": template(app, "registry.example.com/jobs:5") });
  let owner = json!([{ "apiVersion": "batch/v1", "kind": "CronJob", "name": "nightly-report", "uid": "1" }]);
  store::<JobInfo>(
    vec![
      object(
        "nightly-report-29384",
        "shop",
        9,
        &none,
        json!({
          "owner": owner, "spec": job_spec("nightly-report"), "status": {
          "failed": 4, "startTime": ago(9).to_string(),
          "conditions": [{ "type": "Failed", "status": "True", "lastTransitionTime": ago(8).to_string() }],
        },
        }),
      ),
      object(
        "nightly-report-29383",
        "shop",
        33,
        &none,
        json!({
          "owner": owner, "spec": job_spec("nightly-report"),
          "status": { "succeeded": 1, "startTime": ago(33).to_string(), "completionTime": ago(32).to_string() },
        }),
      ),
      object(
        "migrate-orders",
        "shop",
        1,
        &helm,
        json!({
          "spec": job_spec("migrate-orders"), "status": { "active": 1, "startTime": ago(1).to_string() },
        }),
      ),
    ],
    cx,
  );
  let cron = |schedule: &str, suspend: bool| json!({ "schedule": schedule, "suspend": suspend, "jobTemplate": { "spec": job_spec("cron") } });
  store::<CronJobInfo>(
    vec![
      object(
        "nightly-report",
        "shop",
        2_000,
        &helm,
        json!({
          "spec": cron("0 2 * * *", false), "status": { "lastScheduleTime": ago(9).to_string() },
        }),
      ),
      object(
        "prune-carts",
        "shop",
        2_000,
        &helm,
        json!({ "spec": cron("*/15 * * * *", true) }),
      ),
    ],
    cx,
  );
  store::<ServiceInfo>(
    vec![object(
      "web",
      "shop",
      900,
      &helm,
      json!({
        "spec": { "type": "ClusterIP", "clusterIP": "10.43.12.8", "selector": { "app": "web" },
          "ports": [{ "name": "http", "port": 80, "targetPort": 8080, "protocol": "TCP" }] },
      }),
    )],
    cx,
  );
  let rules = |hosts: &[&str]| json!({ "ingressClassName": "nginx", "rules": hosts.iter().map(|host| json!({ "host": host })).collect::<Vec<_>>() });
  store::<IngressInfo>(
    vec![
      object(
        "storefront",
        "shop",
        900,
        &helm,
        json!({
          "spec": rules(&["shop.example.com", "www.example.com"]),
          "status": { "loadBalancer": { "ingress": [{ "ip": "203.0.113.10" }] } },
        }),
      ),
      object(
        "previews",
        "shop",
        90,
        &none,
        json!({ "spec": rules(&["*.preview.example.com"]) }),
      ),
    ],
    cx,
  );
  let claim =
    |class: &str| json!({ "accessModes": ["ReadWriteOnce"], "storageClassName": class, "volumeName": "pvc-0b9d3e" });
  store::<PvcInfo>(
    vec![
      object(
        "data-postgres-0",
        "shop",
        900,
        &none,
        json!({
          "spec": claim("fast-ssd"), "status": { "phase": "Bound", "capacity": { "storage": "50Gi" }, "accessModes": ["ReadWriteOnce"] },
        }),
      ),
      object(
        "data-search-0",
        "shop",
        40,
        &none,
        json!({ "spec": claim("fast-ssd"), "status": { "phase": "Pending" } }),
      ),
    ],
    cx,
  );
  store::<SecretInfo>(
    vec![
      object(
        "postgres-credentials",
        "shop",
        900,
        &helm,
        json!({
          "type": "Opaque", "data": { "username": "YXBw", "password": "ZXhhbXBsZQ==" },
        }),
      ),
      object(
        "storefront-tls",
        "shop",
        700,
        &none,
        json!({
          "type": "kubernetes.io/tls", "data": { "tls.crt": "LS0t", "tls.key": "LS0t" },
        }),
      ),
    ],
    cx,
  );
  store::<ConfigMapInfo>(
    vec![
      object(
        "web-config",
        "shop",
        900,
        &helm,
        json!({ "data": { "LOG_LEVEL": "info", "FEATURE_SEARCH": "true" } }),
      ),
      object(
        "kube-root-ca.crt",
        "shop",
        900,
        &none,
        json!({ "data": { "ca.crt": "-----BEGIN CERTIFICATE-----" } }),
      ),
    ],
    cx,
  );

  docker_state(cx).update(cx, |state, cx| {
    state.set_namespaces(
      ["default", "shop", "platform", "monitoring", "kube-system"]
        .map(|name| NamespaceInfo {
          name: name.into(),
          status: "Active".into(),
          age: Age::since_unix(Some(ago(9_000).as_second())),
          labels: HashMap::new(),
        })
        .to_vec(),
    );
    state.set_selected_namespace("all".into());
    let host = host();
    state.set_host(Some(Machine::Host(host.clone())));
    state.docker_info = Some(host);
    state.machines_state = LoadState::Loaded;
    state.set_k8s_available(true);
    state.set_pod_metrics(
      [
        ("web-7c9d8b6f5-2xkqp", 42., 188),
        ("web-7c9d8b6f5-9hzwt", 38., 181),
        ("checkout-0", 1_350., 640),
        ("postgres-0", 210., 1_120),
      ]
      .map(|(name, cpu, megabytes)| ("shop".to_string(), name.to_string(), cpu, megabytes * 1024 * 1024))
      .to_vec(),
    );
    state.set_kube_contexts(
      ["staging", "production"]
        .map(|name| KubeContextInfo {
          name: name.into(),
          cluster: name.into(),
          user: "admin".into(),
          namespace: None,
          server: format!("https://{name}.example.com:6443"),
          is_current: name == "staging",
          origin: "~/.kube/config".into(),
        })
        .to_vec(),
    );
    cx.emit(StateChanged::KubeContextsUpdated);
    cx.emit(StateChanged::NamespacesUpdated);
  });
}

fn container(name: &str, image: &str, running: bool, project: Option<&str>, port: Option<u16>) -> ContainerInfo {
  let labels = project
    .map(|project| {
      HashMap::from([
        ("com.docker.compose.project".to_string(), project.to_string()),
        ("com.docker.compose.service".to_string(), name.to_string()),
      ])
    })
    .unwrap_or_default();
  ContainerInfo {
    id: format!("{name:0<64}"),
    name: name.into(),
    image: image.into(),
    image_id: format!("sha256:{image}"),
    state: if running {
      ContainerState::Running
    } else {
      ContainerState::Exited
    },
    status: if running {
      "Up 3 hours".into()
    } else {
      "Exited (1) 2 hours ago".into()
    },
    created: Some(ago(30)),
    ports: port
      .map(|port| PortMapping {
        private_port: port,
        public_port: Some(port),
        protocol: "tcp".into(),
        ip: Some("127.0.0.1".into()),
      })
      .into_iter()
      .collect(),
    labels,
    command: None,
    size_rw: None,
    size_root_fs: None,
    volumes_used: if name == "db" {
      vec!["shop_pgdata".into()]
    } else {
      Vec::new()
    },
    networks_used: vec![project.map_or_else(|| "bridge".into(), |project| format!("{project}_default"))],
    bridge_ip: None,
  }
}

fn load_docker(cx: &mut App) {
  let image = |tag: &str, megabytes: i64, hours: i64| ImageInfo {
    id: format!("sha256:{tag}"),
    repo_tags: vec![tag.into()],
    repo_digests: Vec::new(),
    created: Some(ago(hours)),
    size: megabytes * 1_000_000,
    labels: HashMap::new(),
    architecture: Some("arm64".into()),
    os: Some("linux".into()),
  };
  let volume = |name: &str, megabytes: i64, used: i64| VolumeInfo {
    name: name.into(),
    driver: "local".into(),
    mountpoint: format!("/var/lib/docker/volumes/{name}/_data"),
    created: Some(ago(400)),
    labels: HashMap::new(),
    scope: "local".into(),
    status: None,
    usage_data: Some(VolumeUsage {
      size: megabytes * 1_000_000,
      ref_count: used,
    }),
  };
  let network = |name: &str, subnet: &str, attached: &[&str]| NetworkInfo {
    id: format!("{name:0<64}"),
    name: name.into(),
    driver: "bridge".into(),
    scope: "local".into(),
    internal: false,
    enable_ipv6: false,
    created: Some(ago(400)),
    labels: HashMap::new(),
    options: HashMap::new(),
    ipam: Some(IpamInfo {
      driver: Some("default".into()),
      config: vec![IpamConfig {
        subnet: Some(format!("{subnet}.0.0/16")),
        gateway: Some(format!("{subnet}.0.1")),
        ip_range: None,
      }],
    }),
    containers: attached
      .iter()
      .zip(2..)
      .map(|(name, host)| {
        let endpoint = NetworkContainer {
          name: Some((*name).into()),
          endpoint_id: None,
          mac_address: None,
          ipv4_address: Some(format!("{subnet}.0.{host}/16")),
          ipv6_address: None,
        };
        (format!("{name:0<64}"), endpoint)
      })
      .collect(),
  };
  docker_state(cx).update(cx, |state, cx| {
    state.set_containers(vec![
      container("web", "shop/web:dev", true, Some("shop"), Some(3000)),
      container("db", "postgres:18-alpine", true, Some("shop"), Some(5432)),
      container("worker", "shop/worker:dev", false, Some("shop"), None),
      container("mailpit", "axllent/mailpit:latest", true, None, Some(8025)),
    ]);
    state.set_images(vec![
      image("postgres:18-alpine", 274, 900),
      image("shop/web:dev", 412, 30),
      image("shop/worker:dev", 398, 30),
      image("axllent/mailpit:latest", 31, 2_000),
    ]);
    state.set_volumes(vec![volume("shop_pgdata", 1_840, 1), volume("old_cache", 620, 0)]);
    state.set_networks(vec![
      network("bridge", "172.17", &["mailpit"]),
      network("shop_default", "172.18", &["db", "web"]),
    ]);
    state.is_loading = false;
    cx.emit(StateChanged::ContainersUpdated);
    cx.emit(StateChanged::ImagesUpdated);
    cx.emit(StateChanged::VolumesUpdated);
    cx.emit(StateChanged::NetworksUpdated);
    cx.emit(StateChanged::Loading);
  });
}

/// Log lines of the kinds real services print. They end at once.
pub fn write_logs(
  chunks: &tokio::sync::mpsc::Sender<dockside_core::logs::LogChunk>,
) -> gpui_kit::Task<anyhow::Result<()>> {
  for n in 0..60 {
    let line = match n % 12 {
      5 => r#"{"level":"info","msg":"order placed","order":1042,"total":59.9,"customer":"acme"}"#,
      7 => "\x1b[33mWARN \x1b[0m slow query took 412ms",
      9 => r#"level=debug msg="cache refreshed" entries=128 took=3ms"#,
      11 => "ERROR connection to checkout refused, retrying",
      _ => r#"INFO "GET /products HTTP/1.1" 200 in 12ms"#,
    };
    let line = format!("2026-12-26T12:{:02}:{:02}.120Z {line}\n", n / 6, n * 7 % 60);
    chunks.try_send(dockside_core::logs::LogChunk::new(line)).ok();
  }
  gpui_kit::Task::ready(Ok(()))
}

pub fn load(cx: &mut App) {
  settings_state(cx).update(cx, |state, _| state.settings.kubernetes_enabled = true);
  load_docker(cx);
  load_cluster(cx);
}

fn host() -> DockerHostInfo {
  DockerHostInfo {
    name: "workstation".into(),
    os: "Ubuntu 26.04 LTS".into(),
    kernel: "7.0.0-14-generic".into(),
    arch: "x86_64".into(),
    cpus: 16,
    memory: 64 << 30,
    docker_version: "29.1.3".into(),
    api_version: "1.52".into(),
    storage_driver: "overlayfs".into(),
    docker_root: "/var/lib/docker".into(),
    containers_total: 6,
    containers_running: 5,
    containers_paused: 0,
    containers_stopped: 1,
    images: 4,
    runtime: "runc".into(),
    docker_socket: "/var/run/docker.sock".into(),
  }
}
