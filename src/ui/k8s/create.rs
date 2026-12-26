//! The forms that create objects in a cluster.

use dockside_core::kubernetes::{
  ContainerPortConfig, CreateDeploymentOptions, CreateServiceOptions, ServicePortConfig,
};
use gpui_kit::{App, Window};

use crate::services;
use crate::state::docker_state;
use crate::ui::form::{Column, Field, FormDialog, Page, Reader, number, object_name};

fn pairs() -> Vec<Column> {
  vec![Column::text("name"), Column::text("value").share(2.)]
}

fn name_field(example: &'static str) -> Field {
  Field::text("name", "Name").like(example)
}

/// The one that is shown, or `default` when that is all of them.
fn namespace_field(cx: &App) -> Field {
  let shown = services::selected_namespace(cx).unwrap_or_else(|| "default".into());
  let known = docker_state(cx).read(cx).namespaces.clone();
  Field::text("namespace", "Namespace").value(shown).suggest(known)
}

fn read_name(read: &mut Reader<'_>) -> String {
  read.required("name");
  read.parse("name", object_name).unwrap_or_default()
}

fn read_namespace(read: &mut Reader<'_>) -> String {
  read.required("namespace");
  read.parse("namespace", object_name).unwrap_or_default()
}

/// An amount as the cluster writes it, such as `500m` or `256Mi`.
fn quantity(text: &str) -> Result<String, String> {
  let split = text
    .find(|c: char| !c.is_ascii_digit() && c != '.')
    .unwrap_or(text.len());
  let (number, unit) = text.split_at(split);
  let is_unit = ["", "m", "k", "M", "G", "T", "Ki", "Mi", "Gi", "Ti"].contains(&unit);
  if is_unit && number.parse::<f64>().is_ok_and(|number| number > 0.) {
    Ok(text.to_string())
  } else {
    Err("Write it like 500m or 256Mi".into())
  }
}

fn port(text: &str) -> Result<i32, String> {
  number(text, &(1..=65_535))
}

fn read_deployment(read: &mut Reader<'_>) -> CreateDeploymentOptions {
  let mut ports = Vec::new();
  for row in read.rows("ports") {
    match port(&row[0]) {
      Ok(container_port) => ports.push(ContainerPortConfig {
        name: row[1].clone(),
        container_port,
        protocol: row[2].clone(),
      }),
      Err(why) => read.reject("ports", why),
    }
  }
  let mut amount = |key| read.parse(key, quantity).unwrap_or_default();
  let (cpu_request, cpu_limit) = (amount("cpu-request"), amount("cpu-limit"));
  let (memory_request, memory_limit) = (amount("memory-request"), amount("memory-limit"));
  CreateDeploymentOptions {
    name: read_name(read),
    namespace: read_namespace(read),
    image: read.required("image"),
    replicas: read.number("replicas", 0..=10_000).unwrap_or(1),
    ports,
    env_vars: read.pairs("env"),
    labels: read.pairs("labels"),
    cpu_limit,
    memory_limit,
    cpu_request,
    memory_request,
    image_pull_policy: match read.text("pull").as_str() {
      "Always" => "Always",
      "Never" => "Never",
      _ => "IfNotPresent",
    }
    .to_string(),
    command: read.words("command").unwrap_or_default(),
    args: read.words("args").unwrap_or_default(),
  }
}

pub fn open_deployment(window: &mut Window, cx: &mut App) {
  let pages = vec![
    Page::new(
      "General",
      vec![
        (
          "Deployment",
          vec![
            name_field("web"),
            namespace_field(cx),
            Field::text("image", "Image").like("nginx:alpine"),
            Field::text("replicas", "Pods").value("1"),
            Field::choice("pull", "Pull the image", &["If it is missing", "Always", "Never"]),
          ],
        ),
        (
          "Command",
          vec![
            Field::text("command", "Command")
              .hint("Instead of the image's own.")
              .like("/bin/server"),
            Field::text("args", "Arguments").like("--port 8080"),
          ],
        ),
      ],
    ),
    Page::new(
      "Ports",
      vec![(
        "Ports",
        vec![
          Field::rows(
            "ports",
            "Ports of the container",
            vec![
              Column::text("Port"),
              Column::text("Name, if you like"),
              Column::choice(&["TCP", "UDP"]),
            ],
          )
          .hint("Create a service to reach them under one name."),
        ],
      )],
    ),
    Page::new(
      "Environment",
      vec![(
        "Environment",
        vec![
          Field::rows("env", "Variables", pairs()),
          Field::rows("labels", "Labels", pairs()).hint("Every pod gets app and the deployment's name too."),
        ],
      )],
    ),
    Page::new(
      "Resources",
      vec![
        (
          "Processor",
          vec![
            Field::text("cpu-request", "Set aside").like("100m"),
            Field::text("cpu-limit", "At most").like("500m"),
          ],
        ),
        (
          "Memory",
          vec![
            Field::text("memory-request", "Set aside").like("128Mi"),
            Field::text("memory-limit", "At most")
              .hint("A pod that uses more is ended.")
              .like("256Mi"),
          ],
        ),
      ],
    ),
  ];
  FormDialog::new("New deployment", "Create", pages).open(
    read_deployment,
    |options, _, _, cx| services::create_deployment(options, cx),
    window,
    cx,
  );
}

fn read_service(read: &mut Reader<'_>) -> CreateServiceOptions {
  let mut ports: Vec<ServicePortConfig> = Vec::new();
  let rows = read.rows("ports");
  if rows.is_empty() {
    read.reject("ports", "A service needs a port");
  }
  let needs_names = rows.len() > 1;
  for row in rows {
    let optional = |text: &str, otherwise: i32| if text.is_empty() { Ok(otherwise) } else { port(text) };
    let result = port(&row[0]).and_then(|port| Ok((port, optional(&row[1], port)?, optional(&row[2], 0)?)));
    match result {
      Ok((port, target_port, node_port)) => ports.push(ServicePortConfig {
        // Several have to be told apart.
        name: match row[3].as_str() {
          "" if needs_names => format!("port-{port}"),
          name => name.to_string(),
        },
        port,
        target_port,
        node_port,
        protocol: row[4].clone(),
      }),
      Err(why) => read.reject("ports", why),
    }
  }
  let service_type = read.text("type");
  if service_type == "ClusterIP" && ports.iter().any(|port| port.node_port > 0) {
    read.reject("type", "Only the others have ports on nodes");
  }
  CreateServiceOptions {
    name: read_name(read),
    namespace: read_namespace(read),
    service_type,
    ports,
    selector: read.pairs("selector"),
  }
}

pub fn open_service(window: &mut Window, cx: &mut App) {
  let service = vec![
    name_field("web"),
    namespace_field(cx),
    Field::choice("type", "Reached from", &["ClusterIP", "NodePort", "LoadBalancer"])
      .hint("Inside the cluster, a port of every node, or an address of its own."),
  ];
  let leads_to = vec![
    Field::rows("selector", "Pods with these labels", pairs())
      .hint("Those with app and this service's name, if you leave it empty."),
    Field::rows(
      "ports",
      "Ports",
      vec![
        Column::text("Port"),
        Column::text("In the pod"),
        Column::text("On nodes"),
        Column::text("Name"),
        Column::choice(&["TCP", "UDP"]),
      ],
    )
    .hint("The port in the pod is the same unless you say otherwise."),
  ];
  let pages = vec![Page::new("Service", vec![("Service", service), ("Leads to", leads_to)])];
  FormDialog::new("New service", "Create", pages).open(
    read_service,
    |options, _, _, cx| services::create_service(options, cx),
    window,
    cx,
  );
}

/// What a secret or a config map holds.
struct Data {
  name: String,
  namespace: String,
  entries: Vec<(String, String)>,
}

fn read_data(read: &mut Reader<'_>) -> Data {
  let entries = read.pairs("data");
  let is_key = |key: &str| {
    key
      .bytes()
      .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
  };
  if let Some((key, _)) = entries.iter().find(|(key, _)| !is_key(key)) {
    read.reject(
      "data",
      format!("{key} can only have letters, digits, dots, dashes and underscores"),
    );
  }
  Data {
    name: read_name(read),
    namespace: read_namespace(read),
    entries,
  }
}

fn data_pages(example: &'static str, cx: &App) -> Vec<Page> {
  let about = vec![name_field(example), namespace_field(cx)];
  let columns = vec![Column::text("name"), Column::long("value")];
  let data = vec![Field::rows("data", "Entries", columns).hint("A value can have several lines.")];
  vec![Page::new("Data", vec![("About", about), ("Data", data)])]
}

pub fn open_secret(window: &mut Window, cx: &mut App) {
  let pages = data_pages("credentials", cx);
  let create =
    |data: Data, _, _: &mut Window, cx: &mut App| services::create_secret(data.name, data.namespace, data.entries, cx);
  FormDialog::new("New secret", "Create", pages).open(read_data, create, window, cx);
}

pub fn open_config_map(window: &mut Window, cx: &mut App) {
  let pages = data_pages("settings", cx);
  let create = |data: Data, _, _: &mut Window, cx: &mut App| {
    services::create_configmap(data.name, data.namespace, data.entries, cx);
  };
  FormDialog::new("New config map", "Create", pages).open(read_data, create, window, cx);
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::form::{Value, Values};

  fn service(kind: &str, ports: &[[&str; 5]]) -> Values {
    let text = |text: &str| Value::Text(text.to_string());
    let rows = ports.iter().map(|row| row.map(String::from).to_vec()).collect();
    Values::from([
      ("name", text("web")),
      ("namespace", text("shop")),
      ("type", text(kind)),
      ("ports", Value::Rows(rows)),
    ])
  }

  #[test]
  fn a_mistyped_port_is_never_replaced() {
    let values = service("ClusterIP", &[["80", "http", "", "", "TCP"]]);
    let mut read = Reader::new(&values);
    read_service(&mut read);
    assert_eq!(read.finish(()).unwrap_err()[0].0, "ports");
  }

  #[test]
  fn several_ports_get_names() {
    let values = service(
      "NodePort",
      &[["80", "8080", "30080", "", "TCP"], ["443", "", "", "https", "TCP"]],
    );
    let mut read = Reader::new(&values);
    let options = read_service(&mut read);
    read.finish(()).unwrap();
    assert_eq!(options.ports[0].name, "port-80");
    assert_eq!(options.ports[0].node_port, 30080);
    assert_eq!(
      (options.ports[1].name.as_str(), options.ports[1].target_port),
      ("https", 443)
    );
  }

  #[test]
  fn amounts_have_the_units_of_the_cluster() {
    assert!(quantity("500m").is_ok());
    assert!(quantity("256Mi").is_ok());
    assert!(quantity("256mb").is_err());
    assert!(quantity("Mi").is_err());
  }
}
