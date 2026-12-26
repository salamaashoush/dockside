//! Changing config maps and secrets of a real cluster. Set
//! `DOCKSIDE_TEST_KUBECONFIG` to its kubeconfig.

use dockside_core::kubernetes::{ClusterSession, DataChanges, DataValue, K8sKind, KubeClient};

#[tokio::test]
async fn keys_are_added_changed_and_removed() {
  let Ok(kubeconfig) = std::env::var("DOCKSIDE_TEST_KUBECONFIG") else {
    return;
  };
  let session = ClusterSession {
    kubeconfig: Some(kubeconfig.into()),
    context: None,
  };
  let client = KubeClient::connect_to(&session).await.unwrap();
  let name = "dockside-test-data";
  let first = [
    ("keep".to_string(), "1".to_string()),
    ("drop".to_string(), "2".to_string()),
  ];
  client.delete_configmap(name, "default").await.ok();
  client.delete_secret(name, "default").await.ok();
  client.create_configmap(name, "default", &first).await.unwrap();
  client.create_secret(name, "default", &first).await.unwrap();

  for kind in [K8sKind::ConfigMap, K8sKind::Secret] {
    let before = client.read_data(kind, name, "default").await.unwrap();
    assert_eq!(before.entries.len(), 2);
    let binary = DataValue::Binary(vec![0, 159, 146, 150]);
    let text = DataValue::Text("line one\nüñí\n".into());
    let changes = DataChanges::from([
      ("drop".to_string(), None),
      ("text".to_string(), Some(text.clone())),
      ("binary".to_string(), Some(binary.clone())),
    ]);
    client
      .change_data(kind, name, "default", &changes, &before)
      .await
      .unwrap();
    let after = client.read_data(kind, name, "default").await.unwrap();
    let keys: Vec<_> = after.entries.keys().map(String::as_str).collect();
    assert_eq!(keys, ["binary", "keep", "text"], "{kind:?}");
    assert_eq!(after.entries["binary"], binary);
    assert_eq!(after.entries["text"], text);

    // What was read first is out of date by now.
    let refused = client.change_data(kind, name, "default", &changes, &before).await;
    assert!(refused.unwrap_err().to_string().contains("in the meantime"));
  }
  client.delete_configmap(name, "default").await.unwrap();
  client.delete_secret(name, "default").await.unwrap();
}
