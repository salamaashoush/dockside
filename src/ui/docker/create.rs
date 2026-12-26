//! The forms that create containers, volumes and networks.

use std::net::IpAddr;

use dockside_core::docker::{ContainerCreateConfig, ContainerFlags, NetworkCreateConfig, VolumeCreateConfig};
use gpui_kit::{App, Window};

use super::images;
use crate::services;
use crate::state::docker_state;
use crate::ui::form::{Column, Field, FormDialog, Page, Reader, number, size};

const AUTOMATIC: &str = "This computer's";

fn docker_name(text: &str) -> Result<String, String> {
  let mut bytes = text.bytes();
  let starts_well = bytes.next().is_some_and(|byte| byte.is_ascii_alphanumeric());
  if starts_well && bytes.all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte)) {
    Ok(text.to_string())
  } else {
    Err("Use letters, digits, dots, dashes and underscores, such as web-1".into())
  }
}

/// A port of this computer, with the address to listen on if it isn't all.
fn host_port(text: &str) -> Result<String, String> {
  let (address, port) = text.rsplit_once(':').unwrap_or(("", text));
  if !address.is_empty() && address.trim_matches(['[', ']']).parse::<IpAddr>().is_err() {
    return Err(format!("{address} isn't an address"));
  }
  if !port.is_empty() {
    number(port, &(1..=u16::MAX))?;
  }
  Ok(text.to_string())
}

/// Rows of a port here, a port there and a protocol.
fn read_ports(read: &mut Reader<'_>) -> Vec<(String, String, String)> {
  let mut ports = Vec::new();
  for row in read.rows("ports") {
    let result = host_port(&row[0]).and_then(|host| Ok((host, number::<u16>(&row[1], &(1..=u16::MAX))?)));
    match result {
      Ok((host, container)) => ports.push((host, container.to_string(), row[2].to_lowercase())),
      Err(why) => read.reject("ports", why),
    }
  }
  ports
}

/// Rows of a folder or volume, where it goes, and whether it stays as it is.
fn read_mounts(read: &mut Reader<'_>) -> Vec<(String, String, bool)> {
  let mut mounts = Vec::new();
  for row in read.rows("mounts") {
    if row[0].is_empty() {
      read.reject("mounts", format!("Say what to mount at {}", row[1]));
    } else if row[1].starts_with('/') {
      mounts.push((row[0].clone(), row[1].clone(), !row[2].is_empty()));
    } else {
      read.reject("mounts", format!("Say where to mount {}, starting with /", row[0]));
    }
  }
  mounts
}

fn read_container(read: &mut Reader<'_>) -> ContainerCreateConfig {
  let seconds = |read: &mut Reader<'_>, key| read.number::<i64>(key, 1..=86_400).map(|n| n * 1_000_000_000);
  let healthcheck_cmd = read.optional("health").map(|command| vec![command]);
  let memory_bytes = read.parse("memory", size);
  let memory_swap_bytes = read.parse("swap", |text| if text == "-1" { Ok(-1) } else { size(text) });
  if memory_swap_bytes.is_some() && memory_bytes.is_none() {
    read.reject("swap", "Limit the memory too");
  }
  let restart = read.text("restart").to_lowercase().replace(' ', "-");
  let auto_remove = read.is_on("remove");
  if auto_remove && restart != "never" {
    read.reject("remove", "One that restarts can't be deleted when it stops");
  }
  ContainerCreateConfig {
    image: read.required("image"),
    name: read.parse("name", docker_name),
    platform: read.optional("platform").filter(|platform| platform != AUTOMATIC),
    command: read.words("command"),
    entrypoint: read.words("entrypoint"),
    working_dir: read.optional("workdir"),
    restart_policy: Some(restart).filter(|restart| restart != "never"),
    flags: ContainerFlags {
      auto_remove,
      privileged: read.is_on("privileged"),
      read_only: read.is_on("read-only"),
      init: read.is_on("init"),
    },
    env_vars: read.pairs("env"),
    ports: read_ports(read),
    volumes: read_mounts(read),
    network: read.optional("network"),
    hostname: read.optional("hostname"),
    labels: read.pairs("labels"),
    cpus: read.number("cpus", 0.01..=1024.),
    memory_bytes,
    memory_swap_bytes,
    pids_limit: read.number("pids", 1..=4_194_304),
    healthcheck_cmd,
    healthcheck_interval_ns: seconds(read, "health-interval"),
    healthcheck_timeout_ns: seconds(read, "health-timeout"),
    healthcheck_start_period_ns: seconds(read, "health-start"),
    healthcheck_retries: read.number("health-retries", 1..=1000),
  }
}

pub fn open_container(image: &str, window: &mut Window, cx: &mut App) {
  let state = docker_state(cx).read(cx);
  let mut known: Vec<String> = state.images.iter().flat_map(images::tags).cloned().collect();
  known.sort();
  let networks: Vec<String> = state.networks.iter().map(|network| network.name.clone()).collect();
  let names = || vec![Column::text("NAME"), Column::text("value").share(2.)];
  let pages = vec![
    Page::new(
      "General",
      vec![
        (
          "Container",
          vec![
            Field::text("image", "Image")
              .hint("Pulled first if it isn't here.")
              .like("nginx:alpine")
              .value(image)
              .suggest(known),
            Field::text("name", "Name").like("Made up by Docker"),
            Field::choice(
              "restart",
              "Restart",
              &["Never", "On failure", "Unless stopped", "Always"],
            )
            .hint("When it ends by itself."),
            Field::switch("remove", "Delete it when it stops"),
          ],
        ),
        (
          "Command",
          vec![
            Field::text("command", "Command")
              .hint("Instead of the image's own.")
              .like(r#"sh -c "echo hello""#),
            Field::text("entrypoint", "Entry point").hint("The program the command is given to."),
            Field::text("workdir", "Working folder").like("/app"),
          ],
        ),
      ],
    ),
    Page::new(
      "Network",
      vec![(
        "Network",
        vec![
          Field::rows(
            "ports",
            "Published ports",
            vec![
              Column::text("Port here").share(2.),
              Column::text("Port in the container").share(2.),
              Column::choice(&["TCP", "UDP"]),
            ],
          )
          .hint("Others on your network can use them, unless you write 127.0.0.1:8080. Without a port here, Docker picks one."),
          Field::text("network", "Network").like("bridge").suggest(networks),
          Field::text("hostname", "Host name"),
        ],
      )],
    ),
    Page::new(
      "Storage",
      vec![(
        "Storage",
        vec![
          Field::rows(
            "mounts",
            "Folders and volumes",
            vec![
              Column::text("Folder here, or name of a volume"),
              Column::text("Folder in the container"),
              Column::switch("Read-only"),
            ],
          )
          .hint("A volume that doesn't exist is created."),
          Field::switch("read-only", "Protect everything else")
            .hint("The container can only write to its folders and volumes."),
        ],
      )],
    ),
    Page::new(
      "Environment",
      vec![(
        "Environment",
        vec![
          Field::rows("env", "Variables", names()),
          Field::rows("labels", "Labels", names()),
        ],
      )],
    ),
    Page::new(
      "Limits",
      vec![
        (
          "Limits",
          vec![
            Field::text("cpus", "Processors").like("1.5"),
            Field::text("memory", "Memory").like("512m"),
            Field::text("swap", "Memory and swap")
              .hint("Both together. -1 means as much as there is.")
              .like("1g"),
            Field::text("pids", "Processes").like("200"),
          ],
        ),
        (
          "Running",
          vec![
            Field::choice(
              "platform",
              "Platform",
              &[AUTOMATIC, "linux/amd64", "linux/arm64", "linux/arm/v7"],
            ),
            Field::switch("init", "Clean up after its processes")
              .hint("A small init process takes care of ones whose parent ended."),
            Field::switch("privileged", "Privileged").hint("Gives it nearly full control of the machine it runs on."),
          ],
        ),
      ],
    ),
    Page::new(
      "Health",
      vec![(
        "Health check",
        vec![
          Field::text("health", "Command")
            .hint("Runs in the container. It is healthy while this succeeds.")
            .like("curl -f http://localhost/"),
          Field::text("health-interval", "Every").hint("In seconds.").like("30"),
          Field::text("health-timeout", "Give up after").hint("In seconds.").like("30"),
          Field::text("health-retries", "Unhealthy after").hint("Failures in a row.").like("3"),
          Field::text("health-start", "Time to start")
            .hint("In seconds. Failures don't count until then.")
            .like("0"),
        ],
      )],
    ),
  ];
  FormDialog::new("Run a container", "Run", pages)
    .other("Create only")
    .open(
      read_container,
      |config, only_create, _, cx| services::create_container(config, !only_create, cx),
      window,
      cx,
    );
}

pub fn open_volume(window: &mut Window, cx: &mut App) {
  let fields = vec![
    Field::text("name", "Name").like("Made up by Docker"),
    Field::rows(
      "labels",
      "Labels",
      vec![Column::text("name"), Column::text("value").share(2.)],
    ),
  ];
  let driver = vec![
    Field::text("driver", "Driver")
      .hint("A plugin, unless it is local.")
      .value("local"),
    Field::rows(
      "options",
      "Options",
      vec![Column::text("type"), Column::text("nfs").share(2.)],
    )
    .hint("For a network share: type nfs, o addr=192.0.2.1,rw and device :/exports/data."),
  ];
  let read = |read: &mut Reader<'_>| VolumeCreateConfig {
    name: read.parse("name", docker_name).unwrap_or_default(),
    driver: read.optional("driver").unwrap_or_else(|| "local".into()),
    labels: read.pairs("labels"),
    options: read.pairs("options"),
  };
  let pages = vec![Page::new(
    "Volume",
    vec![("Volume", fields), ("Where it is kept", driver)],
  )];
  FormDialog::new("New volume", "Create", pages).open(
    read,
    |config, _, _, cx| services::create_volume(config, cx),
    window,
    cx,
  );
}

fn subnet(text: &str) -> Result<String, String> {
  let is_subnet = text.split_once('/').is_some_and(|(address, bits)| {
    let most = match address.parse::<IpAddr>() {
      Ok(IpAddr::V4(_)) => 32,
      Ok(IpAddr::V6(_)) => 128,
      Err(_) => return false,
    };
    bits.parse::<u8>().is_ok_and(|bits| bits <= most)
  });
  if is_subnet {
    Ok(text.to_string())
  } else {
    Err("Write it like 172.30.0.0/24".into())
  }
}

fn read_network(read: &mut Reader<'_>) -> NetworkCreateConfig {
  read.required("name");
  let subnet = read.parse("subnet", subnet);
  let gateway = read.parse("gateway", |text| {
    text
      .parse::<IpAddr>()
      .map(|address| address.to_string())
      .map_err(|_| "Write it like 172.30.0.1".to_string())
  });
  if gateway.is_some() && subnet.is_none() {
    read.reject("subnet", "A gateway needs a subnet");
  }
  NetworkCreateConfig {
    name: read.parse("name", docker_name).unwrap_or_default(),
    driver: read.text("driver"),
    internal: read.is_on("internal"),
    enable_ipv6: read.is_on("ipv6"),
    subnet,
    gateway,
    labels: read.pairs("labels"),
  }
}

pub fn open_network(window: &mut Window, cx: &mut App) {
  let fields = vec![
    Field::text("name", "Name").like("backend"),
    Field::choice("driver", "Driver", &["bridge", "macvlan", "ipvlan", "overlay"]),
    Field::switch("internal", "Internal").hint("Containers on it can't reach anything outside."),
    Field::rows(
      "labels",
      "Labels",
      vec![Column::text("name"), Column::text("value").share(2.)],
    ),
  ];
  let addresses = vec![
    Field::text("subnet", "Subnet").like("Chosen by Docker"),
    Field::text("gateway", "Gateway").like("Chosen by Docker"),
    Field::switch("ipv6", "IPv6"),
  ];
  let pages = vec![Page::new(
    "Network",
    vec![("Network", fields), ("Addresses", addresses)],
  )];
  FormDialog::new("New network", "Create", pages).open(
    read_network,
    |config, _, _, cx| services::create_network(config, cx),
    window,
    cx,
  );
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::form::{Errors, Value, Values};

  fn read(
    texts: &[(&'static str, &str)],
    rows: &[(&'static str, &[&[&str]])],
  ) -> Result<ContainerCreateConfig, Errors> {
    let mut values: Values = texts
      .iter()
      .map(|(key, text)| (*key, Value::Text((*text).to_string())))
      .collect();
    values.entry("restart").or_insert(Value::Text("Never".into()));
    for (key, rows) in rows {
      let row = |row: &&[&str]| row.iter().map(ToString::to_string).collect();
      values.insert(key, Value::Rows(rows.iter().map(row).collect()));
    }
    let mut reader = Reader::new(&values);
    let config = read_container(&mut reader);
    reader.finish(config)
  }

  #[test]
  fn a_filled_in_form_becomes_a_container() {
    let config = read(
      &[
        ("image", "nginx"),
        ("restart", "Unless stopped"),
        ("swap", "-1"),
        ("memory", "512m"),
        ("command", "sh -c 'sleep 1; true'"),
        ("platform", AUTOMATIC),
      ],
      &[
        (
          "ports",
          &[
            &["8080", "80", "TCP"],
            &["127.0.0.1:9090", "80", "TCP"],
            &["", "53", "UDP"],
          ],
        ),
        ("mounts", &[&["data", "/data", "on"]]),
      ],
    )
    .unwrap();
    assert_eq!(config.restart_policy.as_deref(), Some("unless-stopped"));
    assert_eq!(config.memory_bytes, Some(512 << 20));
    assert_eq!(config.memory_swap_bytes, Some(-1));
    assert_eq!(config.command.unwrap(), ["sh", "-c", "sleep 1; true"]);
    assert_eq!(config.platform, None);
    assert_eq!(config.ports.len(), 3);
    assert_eq!(config.ports[2], (String::new(), "53".into(), "udp".into()));
    assert_eq!(config.volumes, [("data".to_string(), "/data".to_string(), true)]);
  }

  #[test]
  fn nothing_wrong_is_passed_over() {
    let wrong =
      |texts: &[(&'static str, &str)], rows: &[(&'static str, &[&[&str]])]| read(texts, rows).unwrap_err()[0].0;
    assert_eq!(wrong(&[], &[]), "image");
    assert_eq!(wrong(&[("image", "a"), ("memory", "512x")], &[]), "memory");
    assert_eq!(wrong(&[("image", "a"), ("swap", "1g")], &[]), "swap");
    assert_eq!(wrong(&[("image", "a"), ("name", "no spaces")], &[]), "name");
    assert_eq!(wrong(&[("image", "a")], &[("ports", &[&["80", "", "TCP"]])]), "ports");
    assert_eq!(
      wrong(&[("image", "a")], &[("ports", &[&["x:80", "80", "TCP"]])]),
      "ports"
    );
    assert_eq!(
      wrong(&[("image", "a")], &[("mounts", &[&["data", "data", ""]])]),
      "mounts"
    );
  }

  #[test]
  fn subnets_have_a_size() {
    assert!(subnet("172.30.0.0/24").is_ok());
    assert!(subnet("fd00::/64").is_ok());
    assert!(subnet("172.30.0.0").is_err());
    assert!(subnet("172.30.0.0/33").is_err());
  }
}
