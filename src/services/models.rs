//! AI models: finding what serves them, and looking after them.

use std::time::Instant;

use dockside_core::colima::{ColimaClient, MachineId};
use dockside_core::docker::{Graphics, RegistrySearchResult};
use dockside_core::models::{ChatMessage, ChatPart, ChatRole, ModelInfo, ModelRunner, RunnerKind};
use gpui_kit::{App, Task};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::task_manager::set_task_progress;
use super::{Tokio, active_machine, ask_docker, finish_operation, is_demo, report_failure, start_task, with_docker};
use crate::state::{DockerRunner, LoadState, StateChanged, docker_state, settings_state};

/// What serves models right now, and the models themselves.
struct Found {
  docker: DockerRunner,
  runners: Vec<ModelRunner>,
  models: anyhow::Result<Vec<ModelInfo>>,
}

pub fn refresh_models(cx: &mut App) {
  if is_demo() {
    return;
  }
  let is_connected = docker_state(cx).read(cx).docker_info.is_some();
  let container = is_connected.then(|| ask_docker(cx, |docker| async move { docker.find_model_runner().await }));
  let address = settings_state(cx).read(cx).settings.ollama_address.clone();
  let state = docker_state(cx);
  cx.spawn(async move |cx| {
    let container = match container {
      Some(container) => Some(container.await),
      None => None,
    };
    let looking = cx.update(|cx| {
      Tokio::spawn(cx, async move {
        let docker = match container {
          None => DockerRunner::NoEngine,
          Some(Err(err)) => DockerRunner::Failed(format!("{err:#}")),
          Some(Ok(None)) => DockerRunner::Missing,
          Some(Ok(Some(container))) => match container.port.filter(|_| container.is_running) {
            Some(port) => DockerRunner::Ready(ModelRunner::docker(port)),
            None => DockerRunner::Stopped,
          },
        };
        let mut runners = Vec::new();
        if let DockerRunner::Ready(runner) = &docker {
          runners.push(runner.clone());
        }
        let ollama = ModelRunner::ollama(&address);
        if ollama.is_running().await {
          runners.push(ollama);
        }
        let mut models = Ok(Vec::new());
        for runner in &runners {
          models = match (models, runner.list().await) {
            (Ok(mut models), Ok(listed)) => {
              models.extend(listed);
              Ok(models)
            }
            (Err(err), _) | (_, Err(err)) => Err(err),
          };
        }
        Found {
          docker,
          runners,
          models,
        }
      })
    });
    let Ok(found) = looking.await else {
      return;
    };
    cx.update(|cx| {
      state.update(cx, |state, cx| {
        state.docker_runner = found.docker;
        state.model_runners = found.runners;
        match found.models {
          Ok(models) => {
            state.models = models;
            state.models_state = LoadState::Loaded;
          }
          Err(err) => state.models_state = LoadState::Error(format!("{err:#}")),
        }
        cx.emit(StateChanged::ModelsUpdated);
      });
    });
  })
  .detach();
}

/// The server that has models of this kind, if it answers.
pub fn model_runner(kind: RunnerKind, cx: &App) -> Option<ModelRunner> {
  let runners = &docker_state(cx).read(cx).model_runners;
  runners.iter().find(|runner| runner.kind == kind).cloned()
}

/// Download Docker's model runner and start it.
pub fn set_up_model_runner(cx: &mut App) {
  let task_id = start_task(cx, "Setting up the model runner...");
  let graphics = find_graphics(cx);
  let (progress, mut events) = unbounded_channel();
  cx.spawn(async move |cx| {
    let mut layers = std::collections::HashMap::new();
    while let Some(event) = events.recv().await {
      let event: dockside_core::docker::PullProgressEvent = event;
      if let (Some(done), Some(total)) = (event.current, event.total) {
        layers.insert(event.id.clone(), (done, total));
      }
      let (done, total) = layers
        .values()
        .fold((0, 0), |sum, layer| (sum.0 + layer.0, sum.1 + layer.1));
      #[allow(clippy::cast_precision_loss, reason = "a fraction of a progress bar")]
      let fraction = (total > 0).then(|| done as f32 / total as f32);
      cx.update(|cx| set_task_progress(cx, task_id, fraction, event.status));
    }
  })
  .detach();
  cx.spawn(async move |cx| {
    let graphics = graphics.await;
    cx.update(|cx| {
      let work = with_docker(cx, move |docker| async move {
        docker
          .create_model_runner(graphics, |event| drop(progress.send(event)))
          .await?;
        wait_until_it_answers(&docker).await
      });
      finish_operation(
        cx,
        task_id,
        work,
        "The model runner is ready",
        "Failed to set up the model runner",
        |(), cx| refresh_models(cx),
      );
    });
  })
  .detach();
}

pub fn start_model_runner(cx: &mut App) {
  let task_id = start_task(cx, "Starting the model runner...");
  let work = with_docker(cx, |docker| async move {
    docker.start_model_runner().await?;
    wait_until_it_answers(&docker).await
  });
  finish_operation(
    cx,
    task_id,
    work,
    "The model runner is ready",
    "Failed to start the model runner",
    |(), cx| refresh_models(cx),
  );
}

async fn wait_until_it_answers(docker: &dockside_core::docker::DockerClient) -> anyhow::Result<()> {
  for _ in 0..100 {
    if let Some(port) = docker.find_model_runner().await?.and_then(|runner| runner.port)
      && ModelRunner::docker(port).is_running().await
    {
      return Ok(());
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
  }
  anyhow::bail!("it started, but can't be reached from this computer")
}

pub fn remove_model_runner(with_models: bool, cx: &mut App) {
  let task_id = start_task(cx, "Removing the model runner...");
  let work = with_docker(cx, move |docker| async move {
    docker.remove_model_runner(with_models).await
  });
  finish_operation(
    cx,
    task_id,
    work,
    "Removed the model runner",
    "Failed to remove the model runner",
    |(), cx| refresh_models(cx),
  );
}

/// Whether the machine the engine runs on has a graphics processor to offer.
fn find_graphics(cx: &mut App) -> Task<Option<Graphics>> {
  let machine = active_machine(cx);
  let probing = Tokio::spawn(cx, async move {
    let probe = move || match machine {
      Some(MachineId::Colima(name)) => ColimaClient::run_command(&name, Graphics::PROBE).ok(),
      Some(MachineId::Host) => {
        let shell = std::process::Command::new("sh").args(["-c", Graphics::PROBE]).output();
        shell
          .ok()
          .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
      }
      None => None,
    };
    tokio::task::spawn_blocking(probe).await.ok().flatten()
  });
  cx.background_executor()
    .spawn(async move { Graphics::from_probe(&probing.await.ok().flatten()?) })
}

pub fn pull_model(kind: RunnerKind, name: &str, cx: &mut App) {
  let Some(runner) = model_runner(kind, cx) else {
    report_failure(format!("{} doesn't answer", kind.name()), cx);
    return;
  };
  let name = name.to_string();
  let task_id = start_task(cx, format!("Getting {name}..."));
  let (success, failure) = (format!("{name} is ready"), format!("Failed to get {name}"));
  let (progress, mut steps) = unbounded_channel();
  let work = Tokio::spawn(cx, async move {
    let mut last = None;
    runner
      .pull(&name, |step| {
        // The server reports far more often than anyone can see.
        let shown = step.fraction.map(|fraction| format!("{fraction:.2}"));
        if last.as_ref() != Some(&shown) {
          last = Some(shown);
          progress.send(step).ok();
        }
      })
      .await
  });
  cx.spawn(async move |cx| {
    while let Some(step) = steps.recv().await {
      cx.update(|cx| set_task_progress(cx, task_id, step.fraction, step.status));
    }
  })
  .detach();
  finish_operation(cx, task_id, work, success, failure, |(), cx| refresh_models(cx));
}

/// Free the memory a model takes until it is asked again.
pub fn unload_model(kind: RunnerKind, name: String, cx: &mut App) {
  let Some(runner) = model_runner(kind, cx) else {
    return;
  };
  let task_id = start_task(cx, format!("Unloading {name}..."));
  let (success, failure) = (format!("Unloaded {name}"), format!("Failed to unload {name}"));
  let work = Tokio::spawn(cx, async move { runner.unload(&name).await });
  finish_operation(cx, task_id, work, success, failure, |(), cx| refresh_models(cx));
}

/// The parts of an answer as the model makes them, and when it did. The model stops when this
/// is dropped.
pub fn ask_model(
  runner: ModelRunner,
  model: String,
  mut messages: Vec<ChatMessage>,
  cx: &mut App,
) -> UnboundedReceiver<(Instant, anyhow::Result<ChatPart>)> {
  let settings = &settings_state(cx).read(cx).settings;
  let temperature = settings.chat_temperature;
  if !settings.chat_instructions.is_empty() {
    let instructions = ChatMessage {
      role: ChatRole::System,
      content: settings.chat_instructions.clone(),
    };
    messages.insert(0, instructions);
  }
  let (sender, parts) = unbounded_channel();
  Tokio::spawn(cx, async move {
    let answering = runner.chat(&model, &messages, temperature, |part| {
      drop(sender.send((Instant::now(), Ok(part))));
    });
    tokio::select! {
      result = answering => {
        if let Err(err) = result {
          sender.send((Instant::now(), Err(err))).ok();
        }
      }
      () = sender.closed() => {}
    }
  })
  .detach();
  parts
}

/// The models Docker publishes, best liked first.
pub fn list_model_catalog(cx: &mut App) -> Task<anyhow::Result<Vec<RegistrySearchResult>>> {
  ask_docker(cx, |docker| async move {
    let mut models = docker.search_images("ai/", 100).await?;
    // The runner is made for GGUF. The others need a GPU server's software.
    let is_for_others = |name: &str| ["-vllm", "-safetensors", "-mlx"].iter().any(|end| name.ends_with(end));
    models.retain(|model| model.name.starts_with("ai/") && !is_for_others(&model.name));
    models.sort_by_key(|model| std::cmp::Reverse(model.stars));
    Ok(models)
  })
}
