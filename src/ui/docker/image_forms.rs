//! The forms that pull, push, tag and build images.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dockside_core::docker::{ERR_HADOLINT_NOT_INSTALLED, LintReport, hadolint_install_hint, lint_dockerfile};
use gpui_kit::component::{ActiveTheme, Sizable, button::Button, h_flex};
use gpui_kit::{App, Context, Render, Task, Window, div, prelude::*};

use crate::services::{self, ImageBuild};
use crate::state::settings_state;
use crate::terminal::LogStream;
use crate::ui::components::{Tone, render_install_hint, status_dot};
use crate::ui::dialogs;
use crate::ui::docker::lint_report::open_lint_report;
use crate::ui::form::{Column, Field, FormDialog, Page, Reader, Value, Values};

const TYPED: Duration = Duration::from_millis(750);

/// An image's name without its tag, as in `registry.example.com:5000/app`.
fn repository(text: &str) -> Result<String, String> {
  let last = text.rsplit('/').next().unwrap_or_default();
  if last.contains(':') || last.contains('@') {
    return Err("The tag has a field of its own".into());
  }
  let is_allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-/:".contains(c);
  if !last.is_empty() && text.chars().all(is_allowed) {
    Ok(text.to_string())
  } else {
    Err("Use lowercase letters, such as acme/web".into())
  }
}

fn tag(text: &str) -> Result<String, String> {
  let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte);
  if text.len() <= 128 && text.bytes().all(is_allowed) && !text.starts_with(['.', '-']) {
    Ok(text.to_string())
  } else {
    Err("Use letters, digits, dots, dashes and underscores".into())
  }
}

fn platform_field(chosen: String) -> Field {
  Field::text("platform", "Platform")
    .like("This computer's")
    .value(chosen)
    .suggest(["linux/amd64", "linux/arm64", "linux/arm/v7"])
}

pub fn open_tag(source: String, window: &mut Window, cx: &mut App) {
  let fields = vec![
    Field::text("repository", "Name").like("registry.example.com/acme/web"),
    Field::text("tag", "Tag").value("latest"),
  ];
  let read = |read: &mut Reader<'_>| {
    read.required("repository");
    (
      read.parse("repository", repository).unwrap_or_default(),
      read.parse("tag", tag).unwrap_or_else(|| "latest".into()),
    )
  };
  let pages = vec![Page::new("Name", vec![("Another name", fields)])];
  FormDialog::new(format!("Tag {source}"), "Tag", pages).open(
    read,
    move |(repository, tag), _, _, cx| services::tag_image(source.clone(), repository, tag, cx),
    window,
    cx,
  );
}

struct Push {
  repository: String,
  tag: String,
  login: Option<(String, String)>,
}

fn read_push(read: &mut Reader<'_>) -> Push {
  read.required("repository");
  let (user, password) = (read.optional("user"), read.optional("password"));
  if user.is_some() != password.is_some() {
    let missing = if user.is_none() { "user" } else { "password" };
    read.reject(missing, "Both are needed to sign in");
  }
  Push {
    repository: read.parse("repository", repository).unwrap_or_default(),
    tag: read.parse("tag", tag).unwrap_or_else(|| "latest".into()),
    login: user.zip(password),
  }
}

pub fn open_push(repository: &str, tag: &str, window: &mut Window, cx: &mut App) {
  let image = vec![
    Field::text("repository", "Name").value(repository),
    Field::text("tag", "Tag").value(tag),
  ];
  let login = vec![
    Field::text("user", "User").hint("Only if you haven't signed in with docker login."),
    Field::secret("password", "Password or token").hint("Used once and not kept."),
  ];
  let pages = vec![Page::new("Push", vec![("Image", image), ("Sign in", login)])];
  FormDialog::new("Push an image", "Push", pages).open(
    read_push,
    |push, _, _, cx| services::push_image(push.repository, push.tag, push.login, cx),
    window,
    cx,
  );
}

fn read_build(read: &mut Reader<'_>) -> ImageBuild {
  read.required("context");
  let context = read.parse("context", |text| {
    let folder = PathBuf::from(text);
    if folder.is_dir() {
      Ok(folder)
    } else {
      Err("There is no such folder".into())
    }
  });
  let context = context.unwrap_or_default();
  let dockerfile = read.optional("dockerfile").unwrap_or_else(|| "Dockerfile".into());
  if !context.as_os_str().is_empty() && !context.join(&dockerfile).is_file() {
    read.reject("dockerfile", "The folder has no such file");
  }
  ImageBuild {
    context,
    dockerfile,
    tag: read.required("tag"),
    arguments: read.pairs("arguments"),
    target: read.optional("target"),
    platform: read.optional("platform"),
    no_cache: read.is_on("no-cache"),
    pull: read.is_on("pull"),
  }
}

/// What the form for a build starts with.
pub struct BuildForm {
  pub context: String,
  pub dockerfile: String,
  pub target: String,
  pub tag: String,
  pub platform: String,
  pub arguments: Vec<(String, String)>,
}

pub fn open_build(window: &mut Window, cx: &mut App) {
  let form = BuildForm {
    context: String::new(),
    dockerfile: "Dockerfile".into(),
    target: String::new(),
    tag: String::new(),
    platform: settings_state(cx).read(cx).settings.default_pull_platform.clone(),
    arguments: Vec::new(),
  };
  open_build_again(form, window, cx);
}

pub fn open_build_again(form: BuildForm, window: &mut Window, cx: &mut App) {
  let source = vec![
    Field::folder("context", "Folder")
      .hint("Its files can be copied into the image.")
      .value(form.context),
    Field::text("dockerfile", "Dockerfile")
      .hint("In that folder.")
      .value(form.dockerfile),
    Field::text("target", "Stage")
      .hint("To stop at, if it has several.")
      .like("The last")
      .value(form.target),
  ];
  let image = vec![
    Field::text("tag", "Name and tag")
      .like("acme/web:latest")
      .value(form.tag),
    platform_field(form.platform),
  ];
  let arguments = form.arguments.into_iter().map(|(name, value)| vec![name, value]);
  let options = vec![
    Field::rows(
      "arguments",
      "Build arguments",
      vec![Column::text("NAME"), Column::text("value").share(2.)],
    )
    .starting_with(arguments.collect()),
    Field::switch("pull", "Look for newer base images"),
    Field::switch("no-cache", "Build everything again").hint("Instead of using what earlier builds left."),
  ];
  let groups = vec![("Source", source), ("Image", image), ("Options", options)];
  let lint = cx.new(|_| Lint {
    file: None,
    result: None,
    running: None,
  });
  let watched = lint.clone();
  FormDialog::new("Build an image", "Build", vec![Page::new("Build", groups)])
    .note(lint, move |values, cx| {
      watched.update(cx, |lint, cx| lint.follow(values, cx));
    })
    .open(
      read_build,
      |build, _, window, cx| {
        let output = match LogStream::new(120, 40) {
          Ok(output) => Arc::new(output),
          Err(err) => {
            services::report_failure(format!("Can't show the build's output: {err:#}"), cx);
            return;
          }
        };
        let tag = build.tag.clone();
        services::build_image(build, &output, cx);
        dialogs::open_build_output_dialog(&tag, output, window, cx);
      },
      window,
      cx,
    );
}

/// What hadolint thinks of the Dockerfile that is filled in.
struct Lint {
  file: Option<PathBuf>,
  result: Option<Result<LintReport, String>>,
  running: Option<Task<()>>,
}

impl Lint {
  fn follow(&mut self, values: &Values, cx: &mut Context<'_, Self>) {
    let text = |key: &str| match values.get(key) {
      Some(Value::Text(text)) => text.trim().to_string(),
      _ => String::new(),
    };
    let file = Path::new(&text("context")).join(text("dockerfile"));
    if self.file.as_ref() == Some(&file) {
      return;
    }
    self.file = Some(file.clone());
    self.result = None;
    self.running = Some(cx.spawn(async move |this, cx| {
      cx.background_executor().timer(TYPED).await;
      let looked = cx.background_executor().spawn(async move {
        let is_there = file.is_absolute() && file.is_file();
        is_there.then(|| lint_dockerfile(&file).map_err(|err| format!("{err:#}")))
      });
      let result = looked.await;
      let _ = this.update(cx, |this, cx| {
        this.result = result;
        this.running = None;
        cx.notify();
      });
    }));
    cx.notify();
  }
}

/// Such as `2 errors, 1 warning`.
fn describe(report: &LintReport) -> (String, Tone) {
  let counts = [
    (report.error, "error"),
    (report.warning, "warning"),
    (report.info + report.style, "hint"),
  ];
  let counts: Vec<String> = counts
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, what)| format!("{count} {what}{}", if count == 1 { "" } else { "s" }))
    .collect();
  let tone = match (report.error, report.warning) {
    (0, 0) => Tone::Success,
    (0, _) => Tone::Warning,
    _ => Tone::Danger,
  };
  if counts.is_empty() {
    ("The Dockerfile looks good".into(), tone)
  } else {
    (format!("The Dockerfile has {}", counts.join(", ")), tone)
  }
}

impl Render for Lint {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    match &self.result {
      None => div(),
      Some(Err(why)) if why == ERR_HADOLINT_NOT_INSTALLED => {
        div().child(render_install_hint(&hadolint_install_hint(), cx))
      }
      Some(Err(why)) => div()
        .text_sm()
        .text_color(cx.theme().danger)
        .child(format!("Couldn't check the Dockerfile: {why}")),
      Some(Ok(report)) => {
        let (text, tone) = describe(report);
        let file = self.file.clone().unwrap_or_default();
        let shown = report.clone();
        h_flex()
          .gap_2()
          .text_sm()
          .child(status_dot(tone, cx))
          .child(text)
          .when(!report.findings.is_empty(), |el| {
            el.child(
              Button::new("lint-report")
                .label("Show…")
                .outline()
                .small()
                .on_click(move |_, window, cx| {
                  open_lint_report(&file, shown.clone(), window, cx);
                }),
            )
          })
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn names_and_tags_are_kept_apart() {
    assert!(repository("registry.example.com:5000/acme/web").is_ok());
    assert!(repository("web").is_ok());
    for wrong in ["web:1", "Acme/web", "web@sha256:1", "acme/", ""] {
      assert!(repository(wrong).is_err(), "{wrong}");
    }
    assert!(tag("v1.2_3").is_ok());
    assert!(tag("-v1").is_err());
    assert!(tag("a b").is_err());
  }

  #[test]
  fn half_a_login_is_refused() {
    let text = |text: &str| Value::Text(text.to_string());
    let mut values = Values::from([("repository", text("acme/web")), ("user", text("me"))]);
    let mut read = Reader::new(&values);
    read_push(&mut read);
    assert_eq!(read.finish(()).unwrap_err()[0].0, "password");
    values.insert("password", text("token"));
    let mut read = Reader::new(&values);
    let push = read_push(&mut read);
    assert!(read.finish(()).is_ok());
    assert_eq!(push.login, Some(("me".into(), "token".into())));
  }

  #[test]
  fn a_build_needs_its_dockerfile() {
    let folder = tempfile::tempdir().unwrap();
    let text = |text: &str| Value::Text(text.to_string());
    let context = folder.path().display().to_string();
    let values = Values::from([("context", text(&context)), ("tag", text("web"))]);
    let wrong = || {
      let mut read = Reader::new(&values);
      read_build(&mut read);
      read.finish(()).err()
    };
    assert_eq!(wrong().unwrap()[0].0, "dockerfile");
    std::fs::write(folder.path().join("Dockerfile"), "FROM scratch").unwrap();
    assert_eq!(wrong(), None);
  }
}
