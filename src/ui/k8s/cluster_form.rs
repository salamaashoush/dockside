//! Describes a cluster by hand. Files from a provider are better imported.

use dockside_core::kubernetes::{AuthMethod, NewCluster};
use gpui_kit::{App, Window};

use crate::services;
use crate::ui::form::{Column, Field, FormDialog, Page, Reader};

const SIGN_IN: &str = "sign-in";
const TOKEN: &str = "Token";
const CERTIFICATE: &str = "Certificate";
const COMMAND: &str = "Command";

fn pem(text: &str) -> Result<String, String> {
  if text.contains("-----BEGIN ") && text.contains("-----END ") {
    Ok(format!("{text}\n"))
  } else {
    Err("Paste all of it, with its BEGIN and END lines".into())
  }
}

fn read_auth(read: &mut Reader<'_>) -> AuthMethod {
  match read.text(SIGN_IN).as_str() {
    CERTIFICATE => {
      let [cert_pem, key_pem] = ["certificate", "key"].map(|key| {
        read.required(key);
        read.parse(key, pem).unwrap_or_default()
      });
      AuthMethod::ClientCert { cert_pem, key_pem }
    }
    COMMAND => {
      read.required("command");
      let mut words = read.words("command").unwrap_or_default().into_iter();
      AuthMethod::Exec {
        command: words.next().unwrap_or_default(),
        args: words.collect(),
        env: read.pairs("environment"),
      }
    }
    _ => AuthMethod::Token(read.required("token")),
  }
}

fn read_cluster(read: &mut Reader<'_>) -> NewCluster {
  read.required("server");
  let server = read.parse("server", |text| match url::Url::parse(text) {
    Ok(url) if matches!(url.scheme(), "https" | "http") && url.has_host() => Ok(text.to_string()),
    _ => Err("Such as https://cluster.example.com:6443".into()),
  });
  let insecure = read.is_on("insecure");
  if insecure && read.optional("authority").is_some() {
    read.reject("insecure", "The certificate authority would go unused");
  }
  NewCluster {
    context_name: read.required("name"),
    server: server.unwrap_or_default(),
    ca_pem: read.parse("authority", pem),
    insecure,
    namespace: read.optional("namespace"),
    auth: read_auth(read),
  }
}

pub(super) fn open(window: &mut Window, cx: &mut App) {
  let cluster = vec![
    Field::text("name", "Name").like("staging"),
    Field::text("server", "Server").like("https://cluster.example.com:6443"),
    Field::text("namespace", "Namespace")
      .hint("For commands that name none.")
      .like("default"),
  ];
  let sign_in = vec![
    Field::choice(SIGN_IN, "With", &[TOKEN, CERTIFICATE, COMMAND]),
    Field::secret("token", "Token")
      .hint("Such as a service account's.")
      .only_with(SIGN_IN, TOKEN),
    Field::long("certificate", "Client certificate")
      .like("-----BEGIN CERTIFICATE-----")
      .only_with(SIGN_IN, CERTIFICATE),
    Field::long("key", "Client key")
      .like("-----BEGIN PRIVATE KEY-----")
      .only_with(SIGN_IN, CERTIFICATE),
    Field::text("command", "Command")
      .hint("Runs whenever a token is needed.")
      .like("aws eks get-token --cluster-name web")
      .only_with(SIGN_IN, COMMAND),
    Field::rows(
      "environment",
      "Environment",
      vec![Column::text("NAME"), Column::text("value").share(2.)],
    )
    .hint("For the command.")
    .only_with(SIGN_IN, COMMAND),
  ];
  let trust = vec![
    Field::long("authority", "Certificate authority")
      .hint("Needed when the server's certificate isn't publicly trusted.")
      .like("-----BEGIN CERTIFICATE-----"),
    Field::switch("insecure", "Skip the certificate check")
      .hint("Anyone on the network could then pose as the cluster."),
  ];
  let groups = vec![("Cluster", cluster), ("Sign in", sign_in), ("Trust", trust)];
  FormDialog::new("Add a cluster", "Add", vec![Page::new("Cluster", groups)]).open(
    read_cluster,
    |cluster, _, _, cx| services::add_cluster(cluster, cx),
    window,
    cx,
  );
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::form::{Value, Values};

  fn wrong(values: &Values) -> Vec<&'static str> {
    let mut read = Reader::new(values);
    read_cluster(&mut read);
    let errors = read.finish(()).err().unwrap_or_default();
    errors.into_iter().map(|(key, _)| key).collect()
  }

  #[test]
  fn each_way_to_sign_in_needs_its_own() {
    let text = |text: &str| Value::Text(text.to_string());
    let mut values = Values::from([
      ("name", text("staging")),
      ("server", text("https://cluster.example.com:6443")),
      (SIGN_IN, text(TOKEN)),
    ]);
    assert_eq!(wrong(&values), ["token"]);
    values.insert("token", text("abc"));
    assert_eq!(wrong(&values), Vec::<&str>::new());
    values.insert(SIGN_IN, text(CERTIFICATE));
    values.insert("certificate", text("half of it"));
    assert_eq!(wrong(&values), ["certificate", "key"]);
    values.insert(SIGN_IN, text(COMMAND));
    values.insert("command", text("aws 'eks get-token'"));
    let mut read = Reader::new(&values);
    match read_cluster(&mut read).auth {
      AuthMethod::Exec { command, args, .. } => {
        assert_eq!((command.as_str(), args), ("aws", vec!["eks get-token".to_string()]));
      }
      other => panic!("{other:?}"),
    }
  }
}
