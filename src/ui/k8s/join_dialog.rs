//! Says how the current cluster gets another node, and does it where it can.

use dockside_core::kubernetes::{Distro, JoinGuide, NewNode, NodeRole, SshHost, join_guide};
use gpui_kit::component::{ActiveTheme, IconName, WindowExt, button::Button, h_flex, v_flex};
use gpui_kit::{App, Context, Render, SharedString, Window, div, prelude::*, rems};

use crate::services;
use crate::state::docker_state;
use crate::ui::form::{Field, FormDialog, Page, Reader};
use crate::ui::resource::command_block;
use crate::ui::shell::DialogShell;

struct Guide(JoinGuide);

impl Render for Guide {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let theme = cx.theme();
    let (muted, background) = (theme.muted_foreground, theme.muted);
    let steps = self.0.steps.iter().enumerate().map(|(ix, step)| {
      let command = step
        .command
        .as_ref()
        .map(|command| command_block(SharedString::from(format!("command-{ix}")), command, cx));
      h_flex()
        .items_start()
        .gap_3()
        .child(
          h_flex()
            .flex_shrink_0()
            .size(rems(1.5))
            .justify_center()
            .rounded_full()
            .bg(background)
            .text_xs()
            .text_color(muted)
            .child((ix + 1).to_string()),
        )
        .child(
          v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(div().pt_0p5().text_sm().child(step.text.clone()))
            .children(command),
        )
    });
    v_flex()
      .gap_4()
      .children(steps)
      .children(self.0.console_url.clone().map(|url| {
        h_flex().child(
          Button::new("console")
            .label("Open the console")
            .icon(IconName::ExternalLink)
            .outline()
            .on_click(move |_, _, cx| cx.open_url(&url)),
        )
      }))
  }
}

pub fn open_add_node_dialog(window: &mut Window, cx: &mut App) {
  let state = docker_state(cx).read(cx);
  let current = state.current_kube_context_name();
  let context = state
    .kube_contexts
    .iter()
    .find(|context| Some(&context.name) == current.as_ref());
  let server = context.map(|context| context.server.clone()).unwrap_or_default();
  let guide = join_guide(&state.nodes, &server);
  let distro = guide.distro;
  let mut shell = DialogShell::new(guide.title.clone()).width(620.);
  if distro.joins_over_ssh() {
    shell = shell.confirm("Do it over SSH…", move |window, cx| {
      window.close_dialog(cx);
      open_over_ssh(distro, &server, current.as_deref(), window, cx);
    });
  }
  let guide = cx.new(|_| Guide(guide));
  shell.show(guide, window, cx);
}

/// Nothing `ssh` would take for an option, or a shell for more than a word.
fn word(text: &str) -> Result<String, String> {
  let is_allowed = |c: char| c.is_alphanumeric() || "._-:".contains(c);
  if text.starts_with('-') || !text.chars().all(is_allowed) {
    return Err("Use letters, digits, dots, dashes and colons".into());
  }
  Ok(text.to_string())
}

/// Where other machines reach the API server, unless only this one does.
fn reachable(server: &str) -> Option<String> {
  let url = url::Url::parse(server).ok()?;
  let is_local = match url.host()? {
    url::Host::Domain(name) => name == "localhost",
    url::Host::Ipv4(ip) => ip.is_loopback() || ip.is_unspecified(),
    url::Host::Ipv6(ip) => ip.is_loopback() || ip.is_unspecified(),
  };
  (!is_local).then(|| server.to_string())
}

fn read_host(read: &mut Reader<'_>, [address, user, port, key]: [&'static str; 4]) -> SshHost {
  read.required(address);
  SshHost {
    address: read.parse(address, word).unwrap_or_default(),
    user: read.parse(user, word).unwrap_or_else(|| "root".into()),
    port: read.number(port, 1..=u16::MAX).unwrap_or(22),
    key_file: read.optional(key),
  }
}

const MACHINE: [&str; 4] = ["address", "user", "port", "key"];
const SERVER: [&str; 4] = ["server-address", "server-user", "server-port", "server-key"];

fn read_node(read: &mut Reader<'_>) -> NewNode {
  let machine = read_host(read, MACHINE);
  let server = read_host(read, SERVER);
  let api = read.parse("api", |text| match url::Url::parse(text) {
    Ok(url) if url.scheme() == "https" && url.has_host() => Ok(text.to_string()),
    _ => Err("Start with https://".into()),
  });
  NewNode {
    api: api.unwrap_or_else(|| format!("https://{}:6443", server.address)),
    role: if read.text("role") == "Worker" {
      NodeRole::Worker
    } else {
      NodeRole::ControlPlane
    },
    machine,
    server,
  }
}

fn host_fields([address, user, port, key]: [&'static str; 4]) -> [Field; 4] {
  [
    Field::text(address, "Address").like("10.0.0.5"),
    Field::text(user, "User").like("root"),
    Field::text(port, "Port").like("22"),
    Field::text(key, "Private key")
      .like("~/.ssh/id_ed25519")
      .hint("Only if ssh wouldn't find it."),
  ]
}

fn open_over_ssh(distro: Distro, api: &str, context: Option<&str>, window: &mut Window, cx: &mut App) {
  let known = context.and_then(|context| services::last_server(context, cx));
  let nodes = docker_state(cx).read(cx).nodes.iter();
  let servers: Vec<String> = nodes
    .filter(|node| {
      node
        .roles
        .iter()
        .any(|role| role == "control-plane" || role == "master")
    })
    .filter_map(|node| node.internal_ip.clone())
    .collect();
  let machine =
    host_fields(MACHINE)
      .into_iter()
      .chain([Field::choice("role", "Joins as", &["Worker", "Control plane"])]);
  let [address, user, port, key] = host_fields(SERVER);
  let mut server = match known {
    Some(host) => vec![
      address.value(host.address).suggest(servers),
      user.value(host.user),
      port.value(host.port.to_string()),
      key.value(host.identity_file),
    ],
    None => vec![address.suggest(servers), user, port, key],
  };
  if distro == Distro::K3s {
    server.push(
      Field::text("api", "Address of the API")
        .hint("As the new machine reaches it.")
        .like("The server's, port 6443")
        .value(reachable(api).unwrap_or_default()),
    );
  }
  let groups = vec![("New machine", machine.collect()), ("Server of the cluster", server)];
  FormDialog::new("Add a node over SSH", "Add", vec![Page::new("Node", groups)]).open(
    read_node,
    move |node, _, _, cx| services::add_node(distro, node, cx),
    window,
    cx,
  );
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::form::{Value, Values};

  #[test]
  fn addresses_are_no_options() {
    assert!(word("node-1.example.com").is_ok());
    assert!(word("fd00::5").is_ok());
    for wrong in ["-oProxyCommand=x", "a b", "a;b", "a@b"] {
      assert!(word(wrong).is_err(), "{wrong}");
    }
  }

  #[test]
  fn addresses_of_this_computer_are_no_use_to_others() {
    assert_eq!(reachable("https://127.0.0.1:6443"), None);
    assert_eq!(reachable("https://localhost:6443"), None);
    assert!(reachable("https://10.0.0.1:6443").is_some());
  }

  #[test]
  fn the_api_is_on_the_server_unless_said_otherwise() {
    let text = |text: &str| Value::Text(text.to_string());
    let mut values = Values::from([
      ("address", text("10.0.0.5")),
      ("server-address", text("10.0.0.1")),
      ("role", text("Worker")),
    ]);
    let mut read = Reader::new(&values);
    let node = read_node(&mut read);
    let node = read.finish(node).unwrap();
    assert_eq!(node.api, "https://10.0.0.1:6443");
    assert_eq!((node.machine.user.as_str(), node.machine.port), ("root", 22));
    assert_eq!(node.role, NodeRole::Worker);
    values.insert("api", text("http://10.0.0.1"));
    let mut read = Reader::new(&values);
    read_node(&mut read);
    assert_eq!(read.finish(()).unwrap_err()[0].0, "api");
  }
}
