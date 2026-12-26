//! Image operations

use crate::services::finish_operation;
use dockside_core::docker::RegistrySearchResult;
use gpui_kit::{App, Task};

use crate::services::{ask_docker, end_task, start_task, with_docker};
use crate::state::{ImageDetails, ImageScan, StateChanged, docker_state};

use super::super::core::{DispatcherEvent, dispatcher};

pub fn refresh_images(cx: &mut App) {
  super::refresh_list(
    cx,
    |docker| async move { docker.list_images(false).await },
    |state| (&mut state.images, &mut state.images_state),
    StateChanged::ImagesUpdated,
  );
}

pub struct ImageBuild {
  pub context: std::path::PathBuf,
  /// Relative to the context.
  pub dockerfile: String,
  pub tag: String,
  pub arguments: Vec<(String, String)>,
  pub target: Option<String>,
  pub platform: Option<String>,
  pub no_cache: bool,
  pub pull: bool,
}

/// What the build prints goes into `log_stream`.
pub fn build_image(build: ImageBuild, log_stream: &std::sync::Arc<crate::terminal::LogStream>, cx: &mut App) {
  let ImageBuild {
    context,
    dockerfile,
    tag,
    arguments,
    target,
    platform,
    no_cache,
    pull,
  } = build;
  let task_id = start_task(cx, format!("Building {tag}"));
  let failure = format!("Couldn't build {tag}");
  let tag_for_msg = tag.clone();
  let log_for_task = log_stream.clone();

  let tokio_task = with_docker(cx, move |docker| async move {
    let target_ref = target.as_deref();
    let platform_ref = platform.as_deref();
    docker
      .build_image_with_progress(
        &context,
        &dockerfile,
        &tag,
        arguments,
        target_ref,
        platform_ref,
        no_cache,
        pull,
        |ev| {
          // Stitch stream / status / error into one CRLF-terminated
          // chunk so the libghostty grid breaks lines correctly.
          let mut text = String::new();
          if !ev.stream.is_empty() {
            text.push_str(&ev.stream);
          }
          if !ev.status.is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
              text.push('\n');
            }
            text.push_str(&ev.status);
          }
          if !ev.error.is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
              text.push('\n');
            }
            text.push_str("ERROR: ");
            text.push_str(&ev.error);
          }
          if !text.is_empty() {
            let mut bytes = Vec::with_capacity(text.len() + 16);
            let mut prev = 0u8;
            for &b in text.as_bytes() {
              if b == b'\n' && prev != b'\r' {
                bytes.push(b'\r');
              }
              bytes.push(b);
              prev = b;
            }
            log_for_task.feed_bytes(bytes);
          }
        },
      )
      .await
  });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Built {tag_for_msg}"),
    failure,
    |(), cx| {
      refresh_images(cx);
      super::refresh_known_builds(cx);
    },
  );
}

fn set_scan(image_id: &str, scan: ImageScan, cx: &mut App) {
  docker_state(cx).update(cx, |state, cx| {
    state.image_scans.insert(image_id.to_string(), scan);
    cx.emit(StateChanged::ImageDetailsUpdated);
  });
}

/// Scan one image and keep the result.
fn run_scan(image_id: String, image_ref: String, cx: &mut App) -> Task<()> {
  set_scan(&image_id, ImageScan::Running, cx);
  let scan = ask_docker(cx, move |docker| async move {
    let host = docker.docker_host();
    tokio::task::spawn_blocking(move || dockside_core::docker::scan_image(&image_ref, &host)).await?
  });
  cx.spawn(async move |cx| {
    let scan = match scan.await {
      Ok(summary) => ImageScan::Done(summary),
      Err(err) => ImageScan::Failed(err.to_string()),
    };
    cx.update(|cx| set_scan(&image_id, scan, cx));
  })
}

pub fn scan_image(image_id: String, image_ref: String, cx: &mut App) {
  run_scan(image_id, image_ref, cx).detach();
}

/// Scan every image, one after another because each scan is heavy.
pub fn scan_all_images(cx: &mut App) {
  let images = docker_state(cx).read(cx).images.clone();
  if images.is_empty() {
    return;
  }
  let total = images.len();
  let task_id = start_task(cx, format!("Scanning {total} images"));

  cx.spawn(async move |cx| {
    for (done, image) in images.into_iter().enumerate() {
      let reference = image.repo_tags.first().unwrap_or(&image.id).clone();
      let scan = cx.update(|cx| {
        #[allow(clippy::cast_precision_loss, reason = "a fraction of a progress bar")]
        let fraction = done as f32 / total as f32;
        crate::services::task_manager::set_task_progress(
          cx,
          task_id,
          Some(fraction),
          format!("{} of {total}: {reference}", done + 1),
        );
        run_scan(image.id.clone(), reference, cx)
      });
      scan.await;
      let is_missing = cx.update(|cx| {
        matches!(
          docker_state(cx).read(cx).image_scans.get(&image.id),
          Some(ImageScan::Failed(error)) if error == dockside_core::docker::ERR_TRIVY_NOT_INSTALLED
        )
      });
      if is_missing {
        cx.update(|cx| {
          end_task(cx, task_id);
          dispatcher(cx).update(cx, |_, cx| {
            cx.emit(DispatcherEvent::TaskFailed {
              error: "Trivy is not installed. An image's Vulnerabilities tab shows how to get it.".to_string(),
            });
          });
        });
        return;
      }
    }
    cx.update(|cx| {
      end_task(cx, task_id);
      dispatcher(cx).update(cx, |_, cx| {
        cx.emit(DispatcherEvent::TaskCompleted {
          message: format!("Scanned {total} images"),
        });
      });
    });
  })
  .detach();
}

pub fn tag_image(source: String, repo: String, tag: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Tagging {source} as {repo}:{tag}"));
  let (done, failure) = (
    format!("Tagged {source} as {repo}:{tag}"),
    format!("Couldn't tag {source} as {repo}:{tag}"),
  );

  let tokio_task = with_docker(
    cx,
    move |docker| async move { docker.tag_image(&source, &repo, &tag).await },
  );

  finish_operation(cx, task_id, tokio_task, done, failure, |(), cx| {
    refresh_images(cx);
  });
}

pub fn push_image(image: String, tag: String, login: Option<(String, String)>, cx: &mut App) {
  let task = start_task(cx, format!("Pushing {image}:{tag}"));
  let (done, failed) = (format!("Pushed {image}:{tag}"), format!("Couldn't push {image}:{tag}"));
  let (sender, mut lines) = tokio::sync::mpsc::unbounded_channel();
  let work = with_docker(cx, move |docker| async move {
    docker
      .push_image_with_progress(&image, &tag, login, |line| drop(sender.send(line)))
      .await
  });
  cx.spawn(async move |cx| {
    while let Some(line) = lines.recv().await {
      cx.update(|cx| super::super::set_task_progress(cx, task, None, line));
    }
  })
  .detach();
  finish_operation(cx, task, work, done, failed, |(), _| {});
}

/// Stream `docker save` to a path the user picked. Emits progress
/// (bytes-written) as a fraction-less status string so the existing
/// task UI animates without inventing a fake denominator.
pub fn save_image(image_ref: String, dest: std::path::PathBuf, cx: &mut App) {
  let task_id = start_task(cx, format!("Saving {image_ref} to {}", dest.display()));
  let disp = dispatcher(cx);
  let dest_for_msg = dest.clone();

  let tokio_task = with_docker(cx, move |docker| async move {
    docker
      .save_image(&image_ref, &dest, |bytes| {
        tracing::debug!(target: "docker.save", image = %image_ref, bytes);
      })
      .await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await;
    cx.update(|cx| match result {
      Ok(Ok(bytes)) => {
        end_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted {
            message: format!("Saved {} ({})", dest_for_msg.display(), bytesize::ByteSize(bytes)),
          });
        });
      }
      Ok(Err(e)) => {
        end_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed { error: e.to_string() });
        });
      }
      Err(e) => {
        end_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed { error: e.to_string() });
        });
      }
    });
  })
  .detach();
}

/// Read a tarball from `src` and POST it to `/images/load`. The image
/// list is refreshed on success.
pub fn load_image(src: std::path::PathBuf, cx: &mut App) {
  let task_id = start_task(cx, format!("Loading {}", src.display()));
  let src_label = src.display().to_string();

  let tokio_task = with_docker(cx, move |docker| async move {
    docker
      .load_image(&src, |line| {
        tracing::debug!(target: "docker.load", "{line}");
      })
      .await
  });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Loaded the image in {src_label}"),
    format!("Couldn't load {src_label}"),
    |(), cx| {
      refresh_images(cx);
    },
  );
}

/// Ask Docker Hub.
pub fn search_images(term: String, cx: &mut App) -> Task<anyhow::Result<Vec<RegistrySearchResult>>> {
  let work = with_docker(cx, move |docker| async move { docker.search_images(&term, 50).await });
  cx.spawn(async move |_| work.await.unwrap_or_else(|err| Err(err.into())))
}

pub fn pull_image(image: String, platform: Option<String>, cx: &mut App) {
  let task_id = start_task(cx, format!("Pulling image {image}"));
  let success = format!("Pulled {image}");
  let failure = format!("Couldn't pull image {image}");

  // Channel for progress events emitted from the bollard stream task.
  let (tx, mut rx) = tokio::sync::mpsc::channel::<dockside_core::docker::PullProgressEvent>(64);

  let tokio_task = with_docker(cx, move |docker| async move {
    docker
      .pull_image_with_progress(&image, platform.as_deref(), |ev| {
        let _ = tx.try_send(ev);
      })
      .await
  });

  // Drain the progress channel on the UI side and update the task.
  cx.spawn(async move |cx| {
    // Per-layer total/current state for an aggregate fraction.
    let mut totals: std::collections::HashMap<String, (i64, i64)> = std::collections::HashMap::new();
    while let Some(ev) = rx.recv().await {
      if let (Some(cur), Some(tot)) = (ev.current, ev.total)
        && tot > 0
      {
        totals.insert(ev.id.clone(), (cur, tot));
      }
      let (sum_cur, sum_tot): (i64, i64) = totals.values().fold((0i64, 0i64), |(a, b), (c, t)| (a + c, b + t));
      #[allow(clippy::cast_precision_loss)]
      let frac = if sum_tot > 0 {
        (sum_cur as f32) / (sum_tot as f32)
      } else {
        0.0
      };
      let status = if ev.id.is_empty() {
        ev.status.clone()
      } else {
        format!("{}: {}", ev.id, ev.status)
      };
      cx.update(|cx| {
        crate::services::task_manager::set_task_progress(cx, task_id, Some(frac), status);
      });
    }
  })
  .detach();

  finish_operation(cx, task_id, tokio_task, success, failure, |(), cx| refresh_images(cx));
}

/// Load what the list doesn't say about an image, once.
pub fn inspect_image(image_id: String, cx: &mut App) {
  if docker_state(cx).read(cx).image_details.contains_key(&image_id) {
    return;
  }
  let id = image_id.clone();
  let details = ask_docker(cx, move |docker| async move {
    let inspect = docker
      .client()?
      .inspect_image(&id, None::<bollard::query_parameters::InspectImageOptions>)
      .await?;
    let config = inspect.config.unwrap_or_default();
    Ok(ImageDetails {
      platform: inspect
        .os
        .zip(inspect.architecture)
        .map(|(os, architecture)| format!("{os}/{architecture}")),
      config_cmd: config.cmd,
      config_workdir: config.working_dir,
      config_entrypoint: config.entrypoint,
      config_exposed_ports: config.exposed_ports.unwrap_or_default(),
      config_env: config
        .env
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| entry.split_once('='))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect(),
      history: docker.image_history(&id).await?,
    })
  });
  cx.spawn(async move |cx| match details.await {
    Ok(details) => cx.update(|cx| {
      docker_state(cx).update(cx, |state, cx| {
        state.image_details.insert(image_id, details);
        cx.emit(StateChanged::ImageDetailsUpdated);
      });
    }),
    Err(err) => tracing::warn!("Failed to inspect image {image_id}: {err:#}"),
  })
  .detach();
}
