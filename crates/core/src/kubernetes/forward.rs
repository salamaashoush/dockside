//! Reaching a port inside the cluster from this computer.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, anyhow, bail};
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, StatefulSet};
use k8s_openapi::api::core::v1::{Pod, PodSpec, Service};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
use kube::Api;
use kube::api::ListParams;
use kube::core::Selector;
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};

use super::{K8sKind, KubeClient};

/// A port, and what it is called if it has a name.
pub type NamedPort = (u16, Option<String>);

/// What to reach: a pod, or something that has pods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardTarget {
  pub kind: K8sKind,
  pub name: String,
  pub namespace: String,
}

#[derive(Debug, Default)]
struct Activity {
  open: AtomicUsize,
  /// Why the latest connection failed, until one works again.
  error: Mutex<Option<String>>,
}

/// Goes on until it is dropped.
#[derive(Debug)]
pub struct PortForward {
  address: SocketAddr,
  activity: Arc<Activity>,
  task: JoinHandle<()>,
}

impl PortForward {
  /// Where it listens on this computer.
  pub fn address(&self) -> SocketAddr {
    self.address
  }

  pub fn open_connections(&self) -> usize {
    self.activity.open.load(Ordering::Relaxed)
  }

  pub fn error(&self) -> Option<String> {
    let error = self.activity.error.lock();
    error.unwrap_or_else(PoisonError::into_inner).clone()
  }
}

impl Drop for PortForward {
  fn drop(&mut self) {
    self.task.abort();
  }
}

fn port_number(port: i32) -> Option<u16> {
  u16::try_from(port).ok().filter(|port| *port > 0)
}

/// Ports the containers say they listen on, with their names.
fn container_ports(spec: Option<&PodSpec>) -> Vec<NamedPort> {
  let containers = spec.into_iter().flat_map(|spec| &spec.containers);
  let ports = containers.flat_map(|container| container.ports.iter().flatten());
  let ports = ports.filter(|port| port.protocol.as_deref().unwrap_or("TCP") == "TCP");
  ports
    .filter_map(|port| Some((port_number(port.container_port)?, port.name.clone())))
    .collect()
}

fn is_ready(pod: &Pod) -> bool {
  let is_ending = pod.metadata.deletion_timestamp.is_some();
  let conditions = pod.status.iter().flat_map(|status| status.conditions.iter().flatten());
  let mut conditions = conditions.filter(|condition| condition.type_ == "Ready");
  !is_ending && conditions.any(|condition| condition.status == "True")
}

/// A pod that can answer, and the port to use on it.
struct Endpoint {
  pod: String,
  port: u16,
}

impl KubeClient {
  fn namespaced<K>(&self, namespace: &str) -> Api<K>
  where
    K: kube::Resource<Scope = k8s_openapi::NamespaceResourceScope, DynamicType = ()>,
  {
    Api::namespaced(self.client.clone(), namespace)
  }

  /// The selector and the ports of a workload.
  async fn workload(&self, target: &ForwardTarget) -> Result<(LabelSelector, Vec<NamedPort>)> {
    let ForwardTarget { kind, name, namespace } = target;
    let (selector, template) = match kind {
      K8sKind::Deployment => {
        let spec = self.namespaced::<Deployment>(namespace).get(name).await?.spec;
        spec.map(|spec| (spec.selector, spec.template))
      }
      K8sKind::StatefulSet => {
        let spec = self.namespaced::<StatefulSet>(namespace).get(name).await?.spec;
        spec.map(|spec| (spec.selector, spec.template))
      }
      K8sKind::DaemonSet => {
        let spec = self.namespaced::<DaemonSet>(namespace).get(name).await?.spec;
        spec.map(|spec| (spec.selector, spec.template))
      }
      _ => bail!("a {} has no ports to forward", kind.noun()),
    }
    .with_context(|| format!("{name} has no pods"))?;
    Ok((selector, container_ports(template.spec.as_ref())))
  }

  /// The ports `target` offers, with their names.
  pub async fn ports_of(&self, target: &ForwardTarget) -> Result<Vec<NamedPort>> {
    let ForwardTarget { kind, name, namespace } = target;
    match kind {
      K8sKind::Pod => {
        let pod = self.namespaced::<Pod>(namespace).get(name).await?;
        Ok(container_ports(pod.spec.as_ref()))
      }
      K8sKind::Service => {
        let service = self.namespaced::<Service>(namespace).get(name).await?;
        let ports = service.spec.into_iter().flat_map(|spec| spec.ports.unwrap_or_default());
        let ports = ports.filter(|port| port.protocol.as_deref().unwrap_or("TCP") == "TCP");
        Ok(
          ports
            .filter_map(|port| Some((port_number(port.port)?, port.name)))
            .collect(),
        )
      }
      _ => Ok(self.workload(target).await?.1),
    }
  }

  async fn ready_pod(&self, target: &ForwardTarget, selector: &Selector) -> Result<Pod> {
    let params = ListParams::default().labels_from(selector);
    let pods = self.namespaced::<Pod>(&target.namespace).list(&params).await?;
    let ready = pods.items.into_iter().find(is_ready);
    ready.with_context(|| format!("no pod of {} is ready", target.name))
  }

  /// Looked up for every connection, since pods come and go.
  async fn endpoint(&self, target: &ForwardTarget, port: u16) -> Result<Endpoint> {
    if target.kind == K8sKind::Pod {
      let pod = target.name.clone();
      return Ok(Endpoint { pod, port });
    }
    if target.kind != K8sKind::Service {
      let (selector, _) = self.workload(target).await?;
      let pod = self.ready_pod(target, &selector.try_into()?).await?;
      let pod = pod.metadata.name.unwrap_or_default();
      return Ok(Endpoint { pod, port });
    }
    let service = self.namespaced::<Service>(&target.namespace).get(&target.name).await?;
    let spec = service.spec.unwrap_or_default();
    let labels = spec.selector.unwrap_or_default();
    if labels.is_empty() {
      bail!("{} leads to nothing in this cluster", target.name);
    }
    let pod = self.ready_pod(target, &labels.into_iter().collect()).await?;
    let offered = spec.ports.unwrap_or_default();
    let offered = offered.into_iter().find(|offered| offered.port == i32::from(port));
    let offered = offered.with_context(|| format!("{} has no port {port}", target.name))?;
    let port = match offered.target_port {
      None => Some(port),
      Some(IntOrString::Int(port)) => port_number(port),
      Some(IntOrString::String(name)) => container_ports(pod.spec.as_ref())
        .into_iter()
        .find(|(_, other)| other.as_ref() == Some(&name))
        .map(|(port, _)| port),
    };
    Ok(Endpoint {
      pod: pod.metadata.name.unwrap_or_default(),
      port: port.context("no container has the port the service leads to")?,
    })
  }

  async fn carry(&self, target: &ForwardTarget, port: u16, mut local: TcpStream) -> Result<()> {
    let endpoint = self.endpoint(target, port).await?;
    let pods = self.namespaced::<Pod>(&target.namespace);
    let mut forwarder = pods.portforward(&endpoint.pod, &[endpoint.port]).await?;
    let failure = forwarder.take_error(endpoint.port);
    let mut remote = forwarder
      .take_stream(endpoint.port)
      .context("no connection to the pod")?;
    let copied = copy_bidirectional(&mut local, &mut remote).await;
    drop(remote);
    forwarder.abort();
    if let Some(failure) = failure
      && let Some(reason) = failure.await
    {
      bail!("{}", reason.trim());
    }
    // Either side may hang up whenever it likes.
    drop(copied);
    Ok(())
  }

  /// Listen on this computer, and only there, for connections to `port` of
  /// `target`. Without `local`, on the same port if that is free, or else on
  /// any.
  pub async fn forward(&self, target: ForwardTarget, port: u16, local: Option<u16>) -> Result<PortForward> {
    // Fail now rather than on the first connection.
    self.endpoint(&target, port).await?;
    let on = |port: u16| TcpListener::bind((Ipv4Addr::LOCALHOST, port));
    let listener = match local {
      Some(local) => on(local)
        .await
        .map_err(|err| anyhow!("port {local} on this computer can't be used: {err}"))?,
      // The lower ones belong to the system.
      None if port >= 1024 => match on(port).await {
        Ok(listener) => listener,
        Err(_) => on(0).await?,
      },
      None => on(0).await?,
    };
    let address = listener.local_addr()?;
    let activity = Arc::new(Activity::default());
    let (client, shared) = (self.clone(), Arc::clone(&activity));
    let task = tokio::spawn(async move {
      let mut connections = JoinSet::new();
      loop {
        tokio::select! {
          accepted = listener.accept() => {
            let Ok((stream, _)) = accepted else {
              continue;
            };
            let (client, target, activity) = (client.clone(), target.clone(), Arc::clone(&shared));
            connections.spawn(async move {
              activity.open.fetch_add(1, Ordering::Relaxed);
              let result = client.carry(&target, port, stream).await;
              activity.open.fetch_sub(1, Ordering::Relaxed);
              let error = result.err().map(|err| format!("{err:#}"));
              *activity.error.lock().unwrap_or_else(PoisonError::into_inner) = error;
            });
          }
          Some(_) = connections.join_next() => {}
        }
      }
    });
    Ok(PortForward {
      address,
      activity,
      task,
    })
  }
}
