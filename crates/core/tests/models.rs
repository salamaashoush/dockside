//! Against a real model runner, on the engine named by `DOCKSIDE_TEST_DOCKER`
//! whose ports reach this computer. Downloads a model of about 100 MB.

use dockside_core::docker::DockerClient;
use dockside_core::models::{ChatMessage, ChatPart, ChatRole, ModelRunner};
use dockside_core::platform::DockerRuntime;

const MODEL: &str = "ai/smollm2:135M-Q4_K_M";

#[tokio::test]
async fn models_are_pulled_asked_and_deleted() {
  let Ok(address) = std::env::var("DOCKSIDE_TEST_DOCKER") else {
    return;
  };
  let mut docker = DockerClient::new(DockerRuntime::custom(&address));
  docker.connect().await.unwrap();
  docker.remove_model_runner(true).await.unwrap();
  docker.create_model_runner(None, |_| {}).await.unwrap();
  let container = docker.find_model_runner().await.unwrap().unwrap();
  assert!(container.is_running);
  let runner = ModelRunner::docker(container.port.unwrap());
  while !runner.is_running().await {
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
  }

  let mut progress = Vec::new();
  runner.pull(MODEL, |step| progress.push(step.fraction)).await.unwrap();
  assert_eq!(progress.last(), Some(&Some(1.)));
  assert!(runner.pull("ai/not-a-model-at-all", |_| {}).await.is_err());
  let find = async || {
    let models = runner.list().await.unwrap();
    models.into_iter().find(|model| model.name == MODEL)
  };
  let model = find().await.unwrap();
  assert_eq!(model.context_length, Some(8192));
  assert!(!model.is_loaded);

  let question = ChatMessage {
    role: ChatRole::User,
    content: "Say hello.".into(),
  };
  let mut answer = String::new();
  let on_part = |part| {
    if let ChatPart::Text(text) = part {
      answer.push_str(&text);
    }
  };
  runner.chat(MODEL, &[question], None, on_part).await.unwrap();
  assert_ne!(answer, "");
  assert!(find().await.unwrap().is_loaded);
  runner.unload(MODEL).await.unwrap();
  assert!(!find().await.unwrap().is_loaded);
  runner.delete(MODEL).await.unwrap();
  assert_eq!(find().await, None);
}
