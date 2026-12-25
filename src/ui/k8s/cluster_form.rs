use dockside_core::kubernetes::{AuthMethod, NewCluster};
use gpui_kit::component::input::{InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{switch::Switch, v_flex};
use gpui_kit::{App, Context, Entity, Render, SharedString, Window, div, prelude::*, rems};

use crate::ui::components::{form_field, text_field};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Auth {
  Token,
  Certificate,
  Command,
}

const AUTHS: [(Auth, &str); 3] = [
  (Auth::Token, "Token"),
  (Auth::Certificate, "Certificate"),
  (Auth::Command, "Command"),
];

/// Describes a cluster by hand. Files from a provider are better imported.
pub(super) struct ClusterForm {
  name: Entity<InputState>,
  server: Entity<InputState>,
  namespace: Entity<InputState>,
  auth: Auth,
  token: Entity<InputState>,
  certificate: Entity<TextareaState>,
  key: Entity<TextareaState>,
  command: Entity<InputState>,
  authority: Entity<TextareaState>,
  insecure: bool,
}

impl ClusterForm {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let area = |hint: &'static str, window: &mut Window, cx: &mut Context<'_, Self>| {
      cx.new(|cx| TextareaState::new(window, cx).placeholder(hint))
    };
    Self {
      name: cx.new(|cx| InputState::new(window, cx)),
      server: cx.new(|cx| InputState::new(window, cx).placeholder("https://cluster.example.com:6443")),
      namespace: cx.new(|cx| InputState::new(window, cx).placeholder("default")),
      auth: Auth::Token,
      token: cx.new(|cx| InputState::new(window, cx).masked(true)),
      certificate: area("-----BEGIN CERTIFICATE-----", window, cx),
      key: area("-----BEGIN PRIVATE KEY-----", window, cx),
      command: cx.new(|cx| InputState::new(window, cx).placeholder("aws eks get-token --cluster-name my-cluster")),
      authority: area("-----BEGIN CERTIFICATE-----", window, cx),
      insecure: false,
    }
  }

  /// `None` until the name and server are filled in.
  pub fn cluster(&self, cx: &App) -> Option<NewCluster> {
    let line = |input: &Entity<InputState>| {
      let value = input.read(cx).value().trim().to_string();
      (!value.is_empty()).then_some(value)
    };
    let block = |input: &Entity<TextareaState>| {
      let value = input.read(cx).text().to_string().trim().to_string();
      (!value.is_empty()).then_some(value)
    };
    let auth = match self.auth {
      Auth::Token => AuthMethod::Token(line(&self.token).unwrap_or_default()),
      Auth::Certificate => AuthMethod::ClientCert {
        cert_pem: block(&self.certificate).unwrap_or_default(),
        key_pem: block(&self.key).unwrap_or_default(),
      },
      Auth::Command => {
        let command = line(&self.command).unwrap_or_default();
        let mut words = command.split_whitespace().map(ToString::to_string);
        AuthMethod::Exec {
          command: words.next().unwrap_or_default(),
          args: words.collect(),
          env: Vec::new(),
        }
      }
    };
    Some(NewCluster {
      context_name: line(&self.name)?,
      server: line(&self.server)?,
      ca_pem: block(&self.authority),
      insecure: self.insecure,
      namespace: line(&self.namespace),
      auth,
    })
  }
}

impl Render for ClusterForm {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let area = |label: &'static str, state: &Entity<TextareaState>| {
      div().h(rems(5.)).child(Textarea::new(state).aria_label(label).w_full())
    };
    let selected = AUTHS.iter().position(|(auth, _)| *auth == self.auth).unwrap_or(0);
    let tabs = TabBar::new("auth")
      .segmented()
      .selected_index(selected)
      .children(
        AUTHS
          .iter()
          .map(|(_, label)| Tab::new().label(SharedString::from(*label))),
      )
      .on_click(cx.listener(|this, ix: &usize, _, cx| {
        this.auth = AUTHS[*ix].0;
        cx.notify();
      }));
    let auth = match self.auth {
      Auth::Token => v_flex().child(text_field(
        "Token",
        &self.token,
        Some("A bearer token, as service accounts have."),
        cx,
      )),
      Auth::Certificate => v_flex()
        .gap_4()
        .child(form_field(
          "Client certificate",
          area("Client certificate", &self.certificate),
          None,
          cx,
        ))
        .child(form_field("Client key", area("Client key", &self.key), None, cx)),
      Auth::Command => v_flex().child(text_field(
        "Command",
        &self.command,
        Some("Runs whenever a token is needed. It has to be installed."),
        cx,
      )),
    };
    let form = v_flex()
      .gap_4()
      .child(text_field("Name", &self.name, None, cx))
      .child(text_field("Server", &self.server, None, cx))
      .child(text_field(
        "Namespace",
        &self.namespace,
        Some("The one kubectl uses when a command names none."),
        cx,
      ))
      .child(form_field("Sign in with", tabs, None, cx))
      .child(auth)
      .child(form_field(
        "Certificate authority",
        area("Certificate authority", &self.authority),
        Some("Needed when the server's certificate isn't publicly trusted."),
        cx,
      ))
      .child(form_field(
        "Skip certificate check",
        Switch::new("insecure")
          .accessibility_label("Skip certificate check")
          .checked(self.insecure)
          .on_click(cx.listener(|this, checked: &bool, _, cx| {
            this.insecure = *checked;
            cx.notify();
          })),
        Some("Anyone on the network could then pose as the cluster and read your credentials."),
        cx,
      ));
    div().max_h(rems(32.)).overflow_y_scrollbar().child(form.p_1())
  }
}
