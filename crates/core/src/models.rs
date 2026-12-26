//! AI models served on this computer.
//!
//! Docker's model runner and Ollama both answer Ollama's API, so one client
//! manages the models of either and talks to them.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use hyper::{Method, Request, Response};
use hyper_util::client::legacy::{Client, connect::HttpConnector};
use hyper_util::rt::TokioExecutor;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const OLLAMA_ADDRESS: &str = "http://127.0.0.1:11434";
/// Longer than anything on this computer takes to accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunnerKind {
  Docker,
  Ollama,
}

impl RunnerKind {
  pub fn name(self) -> &'static str {
    match self {
      Self::Docker => "Docker",
      Self::Ollama => "Ollama",
    }
  }
}

/// A server that keeps models and runs them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRunner {
  pub kind: RunnerKind,
  /// Without a slash at the end.
  pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
  pub runner: RunnerKind,
  pub name: String,
  pub digest: String,
  /// The number of parameters, such as `8.0B`.
  pub parameters: String,
  pub quantization: String,
  pub format: String,
  pub family: String,
  /// In bytes.
  pub size: Option<u64>,
  /// How many tokens it can take into account.
  pub context_length: Option<u64>,
  /// In seconds since the epoch.
  pub modified: Option<i64>,
  /// Whether it is in memory, ready to answer.
  pub is_loaded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatMessage {
  pub role: ChatRole,
  pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
  System,
  User,
  Assistant,
}

/// A piece of an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatPart {
  /// What a reasoning model thinks before it answers.
  Thought(String),
  Text(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PullProgress {
  pub status: String,
  /// From 0 to 1, once it is known how much there is.
  pub fraction: Option<f32>,
}

impl ModelRunner {
  pub fn docker(port: u16) -> Self {
    Self {
      kind: RunnerKind::Docker,
      address: format!("http://127.0.0.1:{port}"),
    }
  }

  /// Ollama at `address`, or where its own command would look for it.
  pub fn ollama(address: &str) -> Self {
    let host = match address.trim() {
      "" => std::env::var("OLLAMA_HOST").unwrap_or_default(),
      address => address.to_string(),
    };
    Self {
      kind: RunnerKind::Ollama,
      address: ollama_address(&host),
    }
  }

  /// Where programs written for the API of `OpenAI` have to point.
  pub fn openai_address(&self) -> String {
    match self.kind {
      RunnerKind::Docker => format!("{}/engines/v1", self.address),
      RunnerKind::Ollama => format!("{}/v1", self.address),
    }
  }

  pub async fn is_running(&self) -> bool {
    self.get("/api/version").await.is_ok()
  }

  pub async fn list(&self) -> Result<Vec<ModelInfo>> {
    let running = running_names(&self.get("/api/ps").await?);
    let mut models = match self.kind {
      // Only its own list knows sizes and context lengths.
      RunnerKind::Docker => docker_models(&self.get("/models").await?),
      RunnerKind::Ollama => ollama_models(&self.get("/api/tags").await?),
    };
    for model in &mut models {
      model.is_loaded = running.contains(&model.name);
    }
    models.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(models)
  }

  /// Download a model, or bring it up to date.
  pub async fn pull(&self, name: &str, mut on_progress: impl FnMut(PullProgress) + Send) -> Result<()> {
    let mut download = Download::default();
    let response = self
      .send(Method::POST, "/api/pull", Some(&json!({ "model": name })))
      .await?;
    read_lines(response, |line| {
      on_progress(download.read(line));
      Ok(())
    })
    .await
  }

  pub async fn delete(&self, name: &str) -> Result<()> {
    let body = json!({ "model": name });
    self.send(Method::DELETE, "/api/delete", Some(&body)).await.map(drop)
  }

  /// Free the memory a model takes. It loads again when it is next asked.
  pub async fn unload(&self, name: &str) -> Result<()> {
    let (path, body) = match self.kind {
      RunnerKind::Docker => ("/engines/unload", json!({ "models": [name] })),
      RunnerKind::Ollama => ("/api/generate", json!({ "model": name, "keep_alive": 0 })),
    };
    self.send(Method::POST, path, Some(&body)).await.map(drop)
  }

  /// Answer the last of `messages`, passing on the answer as it is made.
  /// Dropping this stops the model.
  pub async fn chat(
    &self,
    model: &str,
    messages: &[ChatMessage],
    temperature: Option<f32>,
    mut on_part: impl FnMut(ChatPart) + Send,
  ) -> Result<()> {
    let mut body = json!({ "model": model, "messages": messages, "stream": true });
    if let Some(temperature) = temperature {
      body["options"] = json!({ "temperature": temperature });
    }
    let response = self.send(Method::POST, "/api/chat", Some(&body)).await?;
    read_lines(response, |line| {
      let message = &line["message"];
      let text = |field: &str| {
        let text = message[field].as_str().filter(|text| !text.is_empty());
        text.map(String::from)
      };
      let thought = text("thinking").map(ChatPart::Thought);
      let parts = thought.into_iter().chain(text("content").map(ChatPart::Text));
      parts.for_each(&mut on_part);
      Ok(())
    })
    .await
  }

  async fn get(&self, path: &str) -> Result<Value> {
    let response = self.send(Method::GET, path, None);
    let response = tokio::time::timeout(CONNECT_TIMEOUT, response)
      .await
      .map_err(|_| anyhow!("{} doesn't answer", self.address))??;
    Ok(serde_json::from_slice(
      &response.into_body().collect().await?.to_bytes(),
    )?)
  }

  async fn send(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Response<Incoming>> {
    let mut connector = HttpConnector::new();
    connector.set_connect_timeout(Some(CONNECT_TIMEOUT));
    let client = Client::builder(TokioExecutor::new()).build::<_, Full<Bytes>>(connector);
    let request = Request::builder()
      .method(method)
      .uri(format!("{}{path}", self.address))
      .header("content-type", "application/json")
      .body(Full::from(body.map(Value::to_string).unwrap_or_default()))?;
    let response = client
      .request(request)
      .await
      .with_context(|| format!("no answer from {} at {}", self.kind.name(), self.address))?;
    if response.status().is_success() {
      return Ok(response);
    }
    let status = response.status();
    let body = response.into_body().collect().await?.to_bytes();
    let reason = failure(&String::from_utf8_lossy(&body));
    bail!("{}", if reason.is_empty() { status.to_string() } else { reason })
  }
}

/// `OLLAMA_HOST` is also what the server listens on, so it may be every
/// address there is.
fn ollama_address(host: &str) -> String {
  let host = host.trim().trim_end_matches('/');
  if host.is_empty() {
    return OLLAMA_ADDRESS.to_string();
  }
  let (scheme, host) = host.split_once("://").unwrap_or(("http", host));
  let host = host.replacen("0.0.0.0", "127.0.0.1", 1);
  if host.contains(':') {
    format!("{scheme}://{host}")
  } else {
    format!("{scheme}://{host}:11434")
  }
}

/// What went wrong, from a body that may or may not be JSON.
fn failure(body: &str) -> String {
  serde_json::from_str::<Value>(body)
    .ok()
    .and_then(|body| {
      let error = &body["error"];
      error.as_str().or_else(|| error["message"].as_str()).map(String::from)
    })
    .unwrap_or_else(|| body.trim().to_string())
}

/// Pass on each line of JSON as it arrives. A line can also say that the
/// server failed halfway.
async fn read_lines(response: Response<Incoming>, mut on_line: impl FnMut(&Value) -> Result<()>) -> Result<()> {
  let mut body = response.into_body();
  let mut pending = Vec::new();
  let mut read = |line: &[u8]| {
    if line.trim_ascii().is_empty() {
      return Ok(());
    }
    let value: Value = serde_json::from_slice(line)?;
    if value["error"].is_null() {
      on_line(&value)
    } else {
      Err(anyhow!(failure(&value.to_string())))
    }
  };
  while let Some(frame) = body.frame().await {
    if let Ok(data) = frame?.into_data() {
      pending.extend_from_slice(&data);
      while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
        let line: Vec<u8> = pending.drain(..=end).collect();
        read(&line)?;
      }
    }
  }
  read(&pending)
}

#[derive(Default)]
struct Download {
  /// Done and total bytes of each part.
  parts: HashMap<String, (u64, u64)>,
}

impl Download {
  fn read(&mut self, line: &Value) -> PullProgress {
    if let (Some(digest), Some(total)) = (line["digest"].as_str(), line["total"].as_u64()) {
      let done = line["completed"].as_u64().unwrap_or(0);
      self.parts.insert(digest.to_string(), (done, total));
    }
    let (done, total) = self
      .parts
      .values()
      .fold((0, 0), |(done, total), part| (done + part.0, total + part.1));
    #[allow(clippy::cast_precision_loss, reason = "a fraction of a progress bar")]
    let fraction = (total > 0).then_some(done as f32 / total as f32);
    let status = if total > 0 {
      let bytes = bytesize::ByteSize;
      format!("{} of {}", bytes(done), bytes(total))
    } else {
      line["status"].as_str().unwrap_or_default().to_string()
    };
    PullProgress { status, fraction }
  }
}

/// The name people use: Docker Hub goes without saying.
fn short_name(name: &str) -> String {
  name.strip_prefix("docker.io/").unwrap_or(name).to_string()
}

fn running_names(response: &Value) -> Vec<String> {
  let models = response["models"].as_array().into_iter().flatten();
  models
    .filter_map(|model| model["name"].as_str().map(short_name))
    .collect()
}

fn docker_models(response: &Value) -> Vec<ModelInfo> {
  #[derive(Deserialize)]
  struct Listed {
    id: String,
    #[serde(default)]
    tags: Vec<String>,
    created: Option<i64>,
    #[serde(default)]
    config: Value,
  }
  let models = response.as_array().into_iter().flatten();
  let listed = models.filter_map(|model| Listed::deserialize(model).ok());
  listed
    .flat_map(|model| {
      let config = &model.config;
      let text = |field: &str| config[field].as_str().unwrap_or_default().trim().to_string();
      let context = format!("{}.context_length", text("architecture"));
      let context = &config["gguf"][&context];
      let info = ModelInfo {
        runner: RunnerKind::Docker,
        name: model.id.clone(),
        digest: model.id.clone(),
        parameters: text("parameters").replace(' ', ""),
        quantization: quantization(&text("quantization")),
        format: text("format"),
        family: text("architecture"),
        size: text("size").parse::<bytesize::ByteSize>().ok().map(|size| size.0),
        context_length: context
          .as_u64()
          .or_else(|| context.as_str().and_then(|length| length.parse().ok())),
        modified: model.created,
        is_loaded: false,
      };
      // Each tag is a name of its own, and the only one that is left when the
      // others are deleted. Without any, there is only the digest.
      let names = if model.tags.is_empty() {
        vec![info.name.clone()]
      } else {
        model.tags.iter().map(|tag| short_name(tag)).collect()
      };
      names.into_iter().map(move |name| ModelInfo { name, ..info.clone() })
    })
    .collect()
}

/// llama.cpp lists every type that shares a number, and the last one is meant.
fn quantization(listed: &str) -> String {
  listed.rsplit('/').next().unwrap_or(listed).to_string()
}

fn ollama_models(response: &Value) -> Vec<ModelInfo> {
  let models = response["models"].as_array().into_iter().flatten();
  models
    .filter_map(|model| {
      let details = &model["details"];
      let text = |field: &str| details[field].as_str().unwrap_or_default().to_string();
      let modified = model["modified_at"].as_str();
      Some(ModelInfo {
        runner: RunnerKind::Ollama,
        name: model["name"].as_str()?.to_string(),
        digest: model["digest"].as_str().unwrap_or_default().to_string(),
        parameters: text("parameter_size"),
        quantization: text("quantization_level"),
        format: text("format"),
        family: text("family"),
        size: model["size"].as_u64(),
        context_length: None,
        modified: modified
          .and_then(|time| time.parse::<jiff::Timestamp>().ok())
          .map(jiff::Timestamp::as_second),
        is_loaded: false,
      })
    })
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn docker_models_are_read() {
    let models = docker_models(&json!([
      {
        "id": "sha256:d2df",
        "tags": ["docker.io/ai/smollm2:135M-Q4_K_M", "docker.io/ai/smollm2:latest"],
        "created": 1_757_923_154,
        "config": {
          "format": "gguf",
          "quantization": "IQ2_XXS/Q4_K_M",
          "parameters": "134.52 M",
          "architecture": "llama",
          "size": "98.87 MiB",
          "gguf": { "llama.context_length": "8192" },
        },
      },
      { "id": "sha256:beef" },
    ]));
    let names: Vec<&str> = models.iter().map(|model| model.name.as_str()).collect();
    assert_eq!(names, ["ai/smollm2:135M-Q4_K_M", "ai/smollm2:latest", "sha256:beef"]);
    let model = &models[0];
    assert_eq!((&*model.parameters, &*model.quantization), ("134.52M", "Q4_K_M"));
    assert_eq!(model.context_length, Some(8192));
    assert_eq!(model.size.map(|size| size >> 20), Some(98));
  }

  #[test]
  fn ollama_models_are_read() {
    let models = ollama_models(&json!({ "models": [{
      "name": "llama3.2:latest",
      "modified_at": "2026-01-02T03:04:05.5+01:00",
      "size": 2_019_393_189_u64,
      "digest": "a80c",
      "details": { "format": "gguf", "family": "llama", "parameter_size": "3.2B", "quantization_level": "Q4_K_M" },
    }] }));
    assert_eq!((&*models[0].name, &*models[0].parameters), ("llama3.2:latest", "3.2B"));
    assert_eq!(models[0].modified, Some(1_767_319_445));
  }

  #[test]
  fn progress_adds_up_over_all_parts() {
    let mut download = Download::default();
    let mut read = |line: Value| download.read(&line);
    assert_eq!(read(json!({ "status": "pulling manifest" })).status, "pulling manifest");
    read(json!({ "digest": "a", "total": 300, "completed": 100 }));
    let progress = read(json!({ "digest": "b", "total": 100, "completed": 100 }));
    assert_eq!(progress.fraction, Some(0.5));
  }

  #[test]
  fn ollama_is_found_where_its_command_looks() {
    for (host, address) in [
      ("", "http://127.0.0.1:11434"),
      ("0.0.0.0", "http://127.0.0.1:11434"),
      ("127.0.0.1:9999", "http://127.0.0.1:9999"),
      ("https://models.example.com:443/", "https://models.example.com:443"),
    ] {
      assert_eq!(ollama_address(host), address);
    }
  }

  /// A server that sends `body` in pieces of three bytes, whatever they cut.
  async fn serve(body: &'static str) -> ModelRunner {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
      let (mut socket, _) = listener.accept().await.unwrap();
      assert_ne!(socket.read(&mut [0; 4096]).await.unwrap(), 0);
      let head = "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n";
      socket.write_all(head.as_bytes()).await.unwrap();
      for piece in body.as_bytes().chunks(3) {
        socket
          .write_all(format!("{:x}\r\n", piece.len()).as_bytes())
          .await
          .unwrap();
        socket.write_all(piece).await.unwrap();
        socket.write_all(b"\r\n").await.unwrap();
        socket.flush().await.unwrap();
        tokio::task::yield_now().await;
      }
      socket.write_all(b"0\r\n\r\n").await.unwrap();
    });
    ModelRunner::docker(port)
  }

  #[tokio::test]
  async fn nothing_is_lost_from_an_answer() {
    let runner = serve(
      "{\"message\":{\"content\":\"\",\"thinking\":\"Hm\"}}\n{\"message\":{\"content\":\"Grüße, \"}}\n\n\
       {\"message\":{\"content\":\"世界\\n\"}}\n{\"message\":{\"content\":\"!\"},\"done\":true}",
    )
    .await;
    let mut parts = Vec::new();
    runner.chat("any", &[], None, |part| parts.push(part)).await.unwrap();
    let text = |text: &str| ChatPart::Text(text.into());
    assert_eq!(
      parts,
      [
        ChatPart::Thought("Hm".into()),
        text("Grüße, "),
        text("世界\n"),
        text("!")
      ]
    );
  }

  #[tokio::test]
  async fn a_failure_halfway_is_noticed() {
    let runner = serve("{\"status\":\"pulling\"}\n{\"error\":\"disk full\"}\n").await;
    let failure = runner.pull("any", |_| {}).await.unwrap_err();
    assert_eq!(failure.to_string(), "disk full");
  }

  #[test]
  fn failures_say_why() {
    assert_eq!(failure(r#"{"error":"no such model"}"#), "no such model");
    assert_eq!(failure(r#"{"error":{"message":"too long"}}"#), "too long");
    assert_eq!(failure("model not found\n"), "model not found");
  }
}
