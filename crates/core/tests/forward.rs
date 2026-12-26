//! Run against a cluster that has a deployment `web` and a service for it in
//! the namespace `shop`, named by `DOCKSIDE_TEST_KUBECONFIG`.

use std::time::Duration;

use dockside_core::kubernetes::{ClusterSession, ForwardTarget, K8sKind, KubeClient, PodLogOptions, PodPhase};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

async fn client() -> Option<KubeClient> {
  let session = ClusterSession {
    kubeconfig: Some(std::env::var_os("DOCKSIDE_TEST_KUBECONFIG")?.into()),
    context: None,
  };
  Some(KubeClient::connect_to(&session).await.unwrap())
}

fn target(kind: K8sKind, name: &str) -> ForwardTarget {
  ForwardTarget {
    kind,
    name: name.into(),
    namespace: "shop".into(),
  }
}

async fn ask(address: std::net::SocketAddr) -> String {
  let mut stream = TcpStream::connect(address).await.unwrap();
  let request = b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
  stream.write_all(request).await.unwrap();
  let mut answer = String::new();
  tokio::time::timeout(Duration::from_secs(20), stream.read_to_string(&mut answer))
    .await
    .unwrap()
    .unwrap();
  answer
}

#[tokio::test]
async fn a_forward_outlives_the_pod_it_leads_to() {
  let Some(client) = client().await else {
    return;
  };
  let service = target(K8sKind::Service, "web");
  let (port, _) = client.ports_of(&service).await.unwrap()[0];
  let forward = client.forward(service, port, None).await.unwrap();
  assert!(forward.address().ip().is_loopback());
  assert!(ask(forward.address()).await.starts_with("HTTP/1.1 200"));

  let pods = client.list_pods(Some("shop")).await.unwrap();
  let of_web = pods
    .iter()
    .filter(|pod| pod.name.starts_with("web-") && pod.phase == PodPhase::Running);
  for pod in of_web {
    client.delete_pod(&pod.name, "shop").await.unwrap();
  }
  for _ in 0..30 {
    tokio::time::sleep(Duration::from_secs(1)).await;
    if client
      .forward(target(K8sKind::Deployment, "web"), 80, None)
      .await
      .is_ok()
    {
      break;
    }
  }
  assert!(ask(forward.address()).await.starts_with("HTTP/1.1 200"));
  assert_eq!(forward.error(), None);

  let taken = forward.address().port();
  let again = client.forward(target(K8sKind::Service, "web"), port, Some(taken)).await;
  assert!(again.unwrap_err().to_string().contains(&taken.to_string()));
  let address = forward.address();
  drop(forward);
  tokio::time::sleep(Duration::from_millis(200)).await;
  assert!(TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn workload_logs_have_every_pod() {
  let Some(client) = client().await else {
    return;
  };
  let deployments = client.list_deployments(Some("shop")).await.unwrap();
  let web = deployments.iter().find(|deployment| deployment.name == "web").unwrap();
  let (sender, mut lines) = tokio::sync::mpsc::channel(256);
  let options = PodLogOptions {
    container: None,
    tail_lines: Some(5),
    timestamps: false,
    previous: false,
  };
  let follow = client.stream_workload_logs("shop", &web.selector, &options, sender);
  let mut pods = std::collections::HashSet::new();
  let collect = async {
    while pods.len() < 2 {
      let line = String::from_utf8(lines.recv().await.unwrap()).unwrap();
      pods.insert(line.split_whitespace().next().unwrap().to_string());
    }
  };
  tokio::select! {
    result = follow => panic!("ended: {result:?}"),
    collected = tokio::time::timeout(Duration::from_secs(20), collect) => collected.unwrap(),
  }
}
