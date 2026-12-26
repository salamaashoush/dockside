//! Objects of kinds an extension adds. Set `DOCKSIDE_TEST_KUBECONFIG` to the
//! kubeconfig of a cluster to add one to.

use dockside_core::kubernetes::{ClusterSession, KubeClient};
use std::process::Command;

const WIDGETS: &str = r"
apiVersion: apiextensions.k8s.io/v1
kind: CustomResourceDefinition
metadata: { name: widgets.test.acme.io }
spec:
  group: test.acme.io
  scope: Namespaced
  names: { plural: widgets, singular: widget, kind: Widget }
  versions:
    - name: v1
      served: true
      storage: true
      additionalPrinterColumns:
        - { name: Size, type: integer, jsonPath: .spec.size }
      schema:
        openAPIV3Schema:
          type: object
          properties: { spec: { type: object, properties: { size: { type: integer } } } }
";

const WIDGET: &str = r"
apiVersion: test.acme.io/v1
kind: Widget
metadata: { name: first, namespace: default }
spec: { size: 3 }
";

#[tokio::test]
async fn custom_objects_are_listed_changed_and_deleted() {
  let Ok(kubeconfig) = std::env::var("DOCKSIDE_TEST_KUBECONFIG") else {
    return;
  };
  let folder = tempfile::tempdir().unwrap();
  let kubectl = |arguments: &[&str], input: &str| {
    let file = folder.path().join("input.yaml");
    std::fs::write(&file, input).unwrap();
    let done = Command::new("kubectl")
      .args(["--kubeconfig", &kubeconfig])
      .args(arguments)
      .args(if input.is_empty() {
        vec![]
      } else {
        vec!["-f", file.to_str().unwrap()]
      })
      .status()
      .unwrap();
    assert!(done.success(), "{arguments:?}");
  };
  kubectl(&["apply"], WIDGETS);
  kubectl(&["wait", "--for=condition=Established", "crd/widgets.test.acme.io"], "");
  kubectl(&["apply"], WIDGET);

  let session = ClusterSession {
    kubeconfig: Some(kubeconfig.clone().into()),
    context: None,
  };
  let client = KubeClient::connect_to(&session).await.unwrap();
  let kinds = client.list_kinds().await.unwrap();
  let widget = kinds.iter().find(|kind| kind.kind == "Widget").unwrap();
  assert!(widget.is_custom() && widget.is_namespaced);
  assert!(
    kinds
      .iter()
      .any(|kind| kind.kind == "ClusterRole" && !kind.is_namespaced)
  );

  let object = client.list_any(widget, None).await.unwrap().remove(0);
  assert_eq!(object.facts, [("Size".to_string(), "3".to_string())]);
  let yaml = client.any_yaml(&object).await.unwrap();
  client
    .apply_any_yaml(&object, &yaml.replace("size: 3", "size: 4"))
    .await
    .unwrap();
  let object = client.list_any(widget, Some("default")).await.unwrap().remove(0);
  assert_eq!(object.facts[0].1, "4");
  // What was read first is out of date by now.
  assert!(client.apply_any_yaml(&object, &yaml).await.is_err());

  client.delete_any(widget, "first", "default").await.unwrap();
  assert_eq!(client.list_any(widget, None).await.unwrap(), []);
  kubectl(&["delete", "crd", "widgets.test.acme.io"], "");
}
