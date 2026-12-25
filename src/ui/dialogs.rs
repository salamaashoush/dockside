//! Opens the dialogs that more than one part of the app offers.

use std::sync::Arc;

use dockside_core::docker::{ComposeProject, LintReport};
use gpui_kit::component::{WindowExt, h_flex, theme::ActiveTheme, v_flex};
use gpui_kit::{App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Task, Window, div, px};

use super::prompt::{Field, ask_optional};
use super::shell::DialogShell;
use crate::services;
use crate::terminal::{LogStream, TerminalView};
use crate::ui::components::{KvCreateDialog, KvResourceKind};
use crate::ui::docker::build_image::BuildImageDialog;
use crate::ui::docker::create_container::CreateContainerDialog;
use crate::ui::docker::create_network::CreateNetworkDialog;
use crate::ui::docker::create_volume::CreateVolumeDialog;
use crate::ui::docker::lint_report::LintReportDialog;
use crate::ui::docker::pull_image::PullImageDialog;
use crate::ui::docker::push_image::PushImageDialog;
use crate::ui::docker::registry::RegistryBrowserDialog;
use crate::ui::docker::tag_image::TagImageDialog;
use crate::ui::k8s::create_deployment::CreateDeploymentDialog;
use crate::ui::k8s::create_service::CreateServiceDialog;

pub fn open_pull_image_dialog(window: &mut Window, cx: &mut App) {
  let form = cx.new(PullImageDialog::new);
  let filled_in = form.clone();
  DialogShell::new("Pull image")
    .confirm("Pull", move |window, cx| {
      let options = filled_in.read(cx).get_options(cx);
      if !options.image.is_empty() {
        window.close_dialog(cx);
        services::pull_image(options.image, options.platform.as_docker_arg().map(String::from), cx);
      }
    })
    .enter_confirms()
    .show(form, window, cx);
}

pub fn open_registry_browser_dialog(window: &mut Window, cx: &mut App) {
  let browser = cx.new(RegistryBrowserDialog::new);
  DialogShell::new("Browse Docker Hub")
    .width(720.)
    .show(browser, window, cx);
}

/// Prompt the user for a path then stream `docker save <image_ref>`
/// bytes to it. The dialog is OS-native (gpui platform layer); the
/// task runs in the background and reports completion via the global
/// dispatcher / task pipeline.
pub fn prompt_save_image_tarball(image_ref: String, _window: &mut Window, cx: &mut App) {
  let suggested = format!("{}.tar", image_ref.replace([':', '/'], "-"));
  let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/"));
  let rx = cx.prompt_for_new_path(&cwd, Some(&suggested));
  cx.spawn(async move |cx| {
    if let Ok(Ok(Some(path))) = rx.await {
      cx.update(|cx| {
        services::save_image(image_ref, path, cx);
      });
    }
  })
  .detach();
}

/// Prompt the user for a tarball on disk and POST it to `/images/load`.
pub fn prompt_load_image_tarball(_window: &mut Window, cx: &mut App) {
  let opts = gpui_kit::PathPromptOptions {
    files: true,
    directories: false,
    multiple: false,
    prompt: Some("Open".into()),
  };
  let rx = cx.prompt_for_paths(opts);
  cx.spawn(async move |cx| {
    if let Ok(Ok(Some(paths))) = rx.await
      && let Some(path) = paths.into_iter().next()
    {
      cx.update(|cx| {
        services::load_image(path, cx);
      });
    }
  })
  .detach();
}

/// Building closes the form and opens its output. Linting shows what it found
/// in the form.
pub fn open_build_image_dialog(window: &mut Window, cx: &mut App) {
  let form = cx.new(BuildImageDialog::new);
  let (built, linted) = (form.clone(), form.clone());
  DialogShell::new("Build image")
    .width(580.)
    .other("Lint", move |_, cx| BuildImageDialog::run_lint(&linted, cx))
    .confirm("Build", move |window, cx| {
      let options = built.read(cx).get_options(cx);
      if options.context_dir.is_empty() || options.tag.is_empty() {
        return;
      }
      let output = match LogStream::new(120, 40) {
        Ok(output) => Arc::new(output),
        Err(err) => {
          services::report_failure(format!("Can't show the build's output: {err:#}"), cx);
          return;
        }
      };
      let tag = options.tag.clone();
      services::build_image(
        options.context_dir,
        options.dockerfile,
        options.tag,
        options.build_args,
        options.target,
        options.platform.as_docker_arg().map(String::from),
        options.no_cache,
        options.pull,
        &output,
        cx,
      );
      window.close_dialog(cx);
      open_build_output_dialog(&tag, output, window, cx);
    })
    .show(form, window, cx);
}

pub fn open_lint_report_dialog(dockerfile: String, report: LintReport, window: &mut Window, cx: &mut App) {
  let report = cx.new(|cx| LintReportDialog::new(dockerfile, report, cx));
  DialogShell::new("Lint report").width(820.).show(report, window, cx);
}

/// Ask for a profile, then watch the project until the output is closed.
pub fn open_compose_watch_dialog(project: ComposeProject, window: &mut Window, cx: &mut App) {
  let profile = Field::new("Profile", "", window, cx)
    .hint("Optional. Services update as their files change, until you close the output.");
  let title = format!("Watch {}", project.name);
  let watch = move |mut values: Vec<String>, window: &mut Window, cx: &mut App| {
    let profile = values.pop().filter(|profile| !profile.is_empty());
    open_compose_watch_output(project.clone(), profile, window, cx);
  };
  ask_optional(title, "Watch", vec![profile], watch, window, cx);
}

/// The output and the command that writes it, which ends with this.
struct WatchOutput {
  output: Entity<TerminalView>,
  _watch: Task<()>,
}

impl Render for WatchOutput {
  fn render(&mut self, _window: &mut Window, _cx: &mut Context<'_, Self>) -> impl IntoElement {
    div().w_full().h(px(480.)).child(self.output.clone())
  }
}

fn open_compose_watch_output(project: ComposeProject, profile: Option<String>, window: &mut Window, cx: &mut App) {
  let stream = match LogStream::new(120, 40) {
    Ok(stream) => Arc::new(stream),
    Err(err) => {
      services::report_failure(format!("Can't show the output: {err:#}"), cx);
      return;
    }
  };
  let title = format!("Watching {}", project.name);
  let output = cx.new(|cx| WatchOutput {
    _watch: services::compose_watch(project, profile, Arc::clone(&stream), cx),
    output: cx.new(|cx| TerminalView::for_log_stream(stream, cx)),
  });
  DialogShell::new(title).width(900.).show(output, window, cx);
}

/// What a build prints, while it does.
struct BuildOutput(Entity<TerminalView>);

impl Render for BuildOutput {
  fn render(&mut self, _window: &mut Window, _cx: &mut Context<'_, Self>) -> impl IntoElement {
    div().w_full().h(px(480.)).child(self.0.clone())
  }
}

fn open_build_output_dialog(tag: &str, stream: Arc<LogStream>, window: &mut Window, cx: &mut App) {
  let output = cx.new(|cx| BuildOutput(cx.new(|cx| TerminalView::for_log_stream(stream, cx))));
  DialogShell::new(format!("Building {tag}"))
    .width(900.)
    .show(output, window, cx);
}

pub fn open_tag_image_dialog(source: String, window: &mut Window, cx: &mut App) {
  let form = cx.new(TagImageDialog::new(source));
  let filled_in = form.clone();
  DialogShell::new("Tag image")
    .confirm("Tag", move |window, cx| {
      let options = filled_in.read(cx).get_options(cx);
      if !options.repo.is_empty() {
        window.close_dialog(cx);
        services::tag_image(options.source, options.repo, options.tag, cx);
      }
    })
    .enter_confirms()
    .show(form, window, cx);
}

pub fn open_push_image_dialog(image: String, tag: String, window: &mut Window, cx: &mut App) {
  let form = cx.new(PushImageDialog::new(image, tag));
  let filled_in = form.clone();
  DialogShell::new("Push image")
    .confirm("Push", move |window, cx| {
      let options = filled_in.read(cx).get_options(cx);
      if !options.image.is_empty() && !options.tag.is_empty() {
        window.close_dialog(cx);
        services::push_image(options.image, options.tag, options.username, options.password, cx);
      }
    })
    .enter_confirms()
    .show(form, window, cx);
}

pub fn open_create_container_dialog(window: &mut Window, cx: &mut App) {
  open_create_container_dialog_for("", window, cx);
}

/// The same dialog with the image filled in.
pub fn open_create_container_dialog_for(image: &str, window: &mut Window, cx: &mut App) {
  let form = cx.new(|cx| CreateContainerDialog::new(image.to_string(), cx));
  let create = |starts: bool| {
    let form = form.clone();
    move |window: &mut Window, cx: &mut App| {
      let options = form.read(cx).get_options(cx, starts);
      if !options.image.is_empty() {
        window.close_dialog(cx);
        services::create_container(options, cx);
      }
    }
  };
  DialogShell::new("New container")
    .width(640.)
    .other("Create only", create(false))
    .confirm("Run", create(true))
    .show(form.clone(), window, cx);
}

pub fn open_create_volume_dialog(window: &mut Window, cx: &mut App) {
  let form = cx.new(CreateVolumeDialog::new);
  let filled_in = form.clone();
  DialogShell::new("New volume")
    .confirm("Create", move |window, cx| {
      let options = filled_in.read(cx).get_options(cx);
      if !options.name.is_empty() {
        window.close_dialog(cx);
        services::create_volume(
          options.name,
          options.driver.as_docker_arg().to_string(),
          options.labels,
          cx,
        );
      }
    })
    .show(form, window, cx);
}

pub fn open_create_network_dialog(window: &mut Window, cx: &mut App) {
  let form = cx.new(CreateNetworkDialog::new);
  let filled_in = form.clone();
  DialogShell::new("New network")
    .confirm("Create", move |window, cx| {
      let options = filled_in.read(cx).get_options(cx);
      if !options.name.is_empty() {
        window.close_dialog(cx);
        services::create_network(options.name, options.enable_ipv6, options.subnet, cx);
      }
    })
    .enter_confirms()
    .show(form, window, cx);
}

pub fn open_create_deployment_dialog(window: &mut Window, cx: &mut App) {
  let form = cx.new(CreateDeploymentDialog::new);
  let filled_in = form.clone();
  DialogShell::new("New deployment")
    .width(560.)
    .confirm("Create", move |window, cx| {
      let options = filled_in.read(cx).get_options(cx);
      if !options.name.is_empty() && !options.image.is_empty() {
        window.close_dialog(cx);
        services::create_deployment(options, cx);
      }
    })
    .show(form, window, cx);
}

pub fn open_create_service_dialog(window: &mut Window, cx: &mut App) {
  let form = cx.new(CreateServiceDialog::new);
  let filled_in = form.clone();
  DialogShell::new("New service")
    .width(560.)
    .confirm("Create", move |window, cx| {
      let options = filled_in.read(cx).get_options(cx);
      if !options.name.is_empty() && !options.ports.is_empty() {
        window.close_dialog(cx);
        services::create_service(options, cx);
      }
    })
    .show(form, window, cx);
}

pub fn open_create_secret_dialog(window: &mut Window, cx: &mut App) {
  open_kv_create_dialog(KvResourceKind::Secret, "New secret", window, cx);
}

pub fn open_create_configmap_dialog(window: &mut Window, cx: &mut App) {
  open_kv_create_dialog(KvResourceKind::ConfigMap, "New config map", window, cx);
}

fn open_kv_create_dialog(kind: KvResourceKind, title: &'static str, window: &mut Window, cx: &mut App) {
  let namespace = crate::state::docker_state(cx).read(cx).selected_namespace.clone();
  let form = cx.new(|cx| KvCreateDialog::new(kind, namespace, cx));
  let filled_in = form.clone();
  DialogShell::new(title)
    .width(580.)
    .confirm("Create", move |window, cx| {
      let Some((kind, name, namespace, entries)) = filled_in.read(cx).values(cx) else {
        return;
      };
      window.close_dialog(cx);
      match kind {
        KvResourceKind::Secret => services::create_secret(name, namespace, entries, cx),
        KvResourceKind::ConfigMap => services::create_configmap(name, namespace, entries, cx),
      }
    })
    .show(form, window, cx);
}

/// Opens the About Dockside dialog
pub fn open_about_dialog(window: &mut Window, cx: &mut App) {
  use gpui_kit::{ImageSource, Resource, SharedString, img};

  window.open_dialog(cx, move |dialog, _window, cx| {
    let colors = cx.theme().colors;
    let version = env!("CARGO_PKG_VERSION");

    dialog.title("About").min_w(px(420.)).child(
      v_flex()
        .w_full()
        .gap(px(20.))
        .p(px(24.))
        // Logo and title
        .child(
          h_flex()
            .gap(px(16.))
            .items_center()
            .child(
              img(ImageSource::Resource(Resource::Embedded(SharedString::from("icon.png"))))
                .size(px(64.))
            )
            .child(
              v_flex()
                .gap(px(4.))
                .child(
                  div()
                    .text_xl()
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .text_color(colors.foreground)
                    .child("Dockside"),
                )
                .child(
                  div()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .child(format!("Version {version}")),
                ),
            ),
        )
        // Description
        .child(
          div()
            .text_sm()
            .text_color(colors.foreground)
            .child("A fast, native desktop application for managing Docker containers, images, volumes, networks, and Kubernetes resources. Built for macOS with GPUI."),
        )
        // Required tools section
        .child(
          v_flex()
            .gap(px(8.))
            .child(
              div()
                .text_xs()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(colors.muted_foreground)
                .child("REQUIRED TOOLS"),
            )
            .child(
              v_flex()
                .gap(px(4.))
                .text_sm()
                .text_color(colors.foreground)
                .child(
                  h_flex()
                    .gap(px(8.))
                    .child(div().text_color(colors.primary).child("Docker"))
                    .child(div().text_color(colors.muted_foreground).child("Container runtime")),
                )
                .child(
                  h_flex()
                    .gap(px(8.))
                    .child(div().text_color(colors.primary).child("Colima"))
                    .child(div().text_color(colors.muted_foreground).child("Virtual machines on macOS")),
                )
                .child(
                  h_flex()
                    .gap(px(8.))
                    .child(div().text_color(colors.primary).child("kubectl"))
                    .child(div().text_color(colors.muted_foreground).child("Kubernetes CLI (optional)")),
                ),
            ),
        )
        // Footer
        .child(
          div()
            .pt(px(8.))
            .border_t_1()
            .border_color(colors.border)
            .child(
              div()
                .text_xs()
                .text_color(colors.muted_foreground)
                .child("Built with GPUI framework"),
            ),
        ),
    )
  });
}
