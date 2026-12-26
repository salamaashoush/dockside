//! The builds an engine remembers, as `docker buildx history` tells them.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context as _, Result, bail};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use jiff::Timestamp;
use serde::Deserialize;

use super::DockerClient;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildStatus {
  Running,
  Done,
  Failed,
  Canceled,
}

/// One line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildRecord {
  pub id: String,
  /// The folder it was made from, and the Dockerfile unless it is called that.
  pub name: String,
  pub status: BuildStatus,
  pub started: Option<Timestamp>,
  pub ended: Option<Timestamp>,
  pub steps: u32,
  /// Steps an earlier build had done already.
  pub cached: u32,
}

impl BuildRecord {
  pub fn seconds(&self) -> Option<f64> {
    seconds_between(self.started?, self.ended?)
  }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BuildStep {
  pub name: String,
  pub is_cached: bool,
  pub seconds: Option<f64>,
  pub error: Option<String>,
  /// What it printed.
  pub output: String,
}

impl BuildStep {
  /// Not in the Dockerfile, such as sending the files to the engine.
  pub fn is_internal(&self) -> bool {
    self.name.starts_with("[internal]")
  }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BuildDetails {
  /// The folder, or the address of a repository.
  pub context: String,
  pub dockerfile: String,
  pub target: Option<String>,
  pub platforms: Vec<String>,
  pub arguments: Vec<(String, String)>,
  /// Why it failed.
  pub error: Option<String>,
  /// The lines of the Dockerfile that failed.
  pub error_source: String,
  /// Such as `busybox:stable`.
  pub base_images: Vec<String>,
  /// Of what it made. One of them is the image's.
  pub digests: Vec<String>,
  pub steps: Vec<BuildStep>,
}

#[allow(
  clippy::cast_precision_loss,
  reason = "a build of 285 years could be off by a millisecond"
)]
fn seconds_between(from: Timestamp, to: Timestamp) -> Option<f64> {
  let milliseconds = to.as_millisecond() - from.as_millisecond();
  (milliseconds >= 0).then_some(milliseconds as f64 / 1000.)
}

#[derive(Deserialize)]
struct Listed {
  #[serde(rename = "ref")]
  reference: String,
  #[serde(default)]
  name: String,
  #[serde(default)]
  status: String,
  created_at: Option<String>,
  completed_at: Option<String>,
  #[serde(default)]
  total_steps: u32,
  #[serde(default)]
  cached_steps: u32,
}

fn parse_list(output: &str) -> Result<Vec<BuildRecord>> {
  let lines = output.lines().filter(|line| !line.trim().is_empty());
  let record = |line: &str| {
    let listed: Listed = serde_json::from_str(line)?;
    // The builder comes first, which the other commands don't take.
    let id = listed.reference.rsplit('/').next().unwrap_or_default().to_string();
    Ok(BuildRecord {
      id,
      name: listed.name,
      status: match listed.status.to_ascii_lowercase().as_str() {
        "completed" => BuildStatus::Done,
        "running" => BuildStatus::Running,
        "canceled" | "cancelled" => BuildStatus::Canceled,
        _ => BuildStatus::Failed,
      },
      started: listed.created_at.as_deref().and_then(crate::time::parse),
      ended: listed.completed_at.as_deref().and_then(crate::time::parse),
      steps: listed.total_steps,
      cached: listed.cached_steps,
    })
  };
  lines.map(record).collect()
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Inspected {
  context: String,
  dockerfile: String,
  target: String,
  platform: Vec<String>,
  build_args: Vec<Named>,
  error: Option<InspectedError>,
  materials: Vec<Material>,
  attachments: Vec<Attachment>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Named {
  name: String,
  value: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct InspectedError {
  message: String,
  sources: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Material {
  #[serde(rename = "URI")]
  uri: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Attachment {
  digest: String,
}

/// `busybox:stable` from `pkg:docker/busybox@stable?platform=linux%2Farm64`.
fn image_of(uri: &str) -> Option<String> {
  let image = uri.strip_prefix("pkg:docker/")?.split('?').next()?;
  Some(image.replacen('@', ":", 1).replace("%2F", "/"))
}

/// The lines of a framed excerpt, whose failing ones begin with `>>>`.
fn excerpt(sources: &str) -> String {
  let bytes = BASE64_STANDARD.decode(sources).unwrap_or_default();
  let text = String::from_utf8_lossy(&bytes);
  let lines = text.lines().filter(|line| line.contains(" | "));
  lines.map(str::trim_end).collect::<Vec<_>>().join("\n")
}

fn parse_details(output: &str) -> Result<BuildDetails> {
  let build: Inspected = serde_json::from_str(output)?;
  let error = build.error.unwrap_or_default();
  Ok(BuildDetails {
    context: build.context,
    dockerfile: build.dockerfile,
    target: (!build.target.is_empty()).then_some(build.target),
    platforms: build.platform,
    arguments: build.build_args.into_iter().map(|arg| (arg.name, arg.value)).collect(),
    error: (!error.message.is_empty()).then_some(error.message),
    error_source: excerpt(&error.sources),
    base_images: build
      .materials
      .iter()
      .filter_map(|material| image_of(&material.uri))
      .collect(),
    digests: build
      .attachments
      .into_iter()
      .map(|attachment| attachment.digest)
      .collect(),
    steps: Vec::new(),
  })
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Progress {
  vertexes: Vec<Vertex>,
  logs: Vec<Log>,
}

#[derive(Deserialize)]
struct Vertex {
  digest: String,
  #[serde(default)]
  name: String,
  started: Option<String>,
  completed: Option<String>,
  #[serde(default)]
  cached: bool,
  #[serde(default)]
  error: String,
}

#[derive(Deserialize)]
struct Log {
  vertex: String,
  #[serde(default)]
  data: String,
}

/// Steps in the order they began, from one JSON document per line.
fn parse_steps(output: &str) -> Vec<BuildStep> {
  #[derive(Default)]
  struct Seen {
    step: BuildStep,
    /// A step may stop and go on, once for each beginning.
    times: BTreeMap<Timestamp, Timestamp>,
    first: Option<Timestamp>,
    output: Vec<u8>,
  }
  let mut order = Vec::new();
  let mut seen: HashMap<String, Seen> = HashMap::new();
  for progress in output
    .lines()
    .filter_map(|line| serde_json::from_str::<Progress>(line).ok())
  {
    for vertex in progress.vertexes {
      let entry = seen.entry(vertex.digest.clone()).or_insert_with(|| {
        order.push(vertex.digest);
        Seen::default()
      });
      if !vertex.name.is_empty() {
        entry.step.name = vertex.name;
      }
      entry.step.is_cached |= vertex.cached;
      if !vertex.error.is_empty() {
        entry.step.error = Some(vertex.error);
      }
      let time = |text: Option<String>| text.as_deref().and_then(crate::time::parse);
      let (started, completed) = (time(vertex.started), time(vertex.completed));
      if let Some(started) = started {
        entry.first = Some(entry.first.map_or(started, |first| first.min(started)));
        if let Some(completed) = completed {
          entry.times.insert(started, completed);
        }
      }
    }
    for log in progress.logs {
      if let Some(entry) = seen.get_mut(&log.vertex) {
        entry
          .output
          .extend(BASE64_STANDARD.decode(log.data).unwrap_or_default());
      }
    }
  }
  let steps = order.into_iter().filter_map(|digest| seen.remove(&digest));
  let mut steps: Vec<(Option<Timestamp>, BuildStep)> = steps
    .map(|seen| {
      let mut step = seen.step;
      let times = seen.times.iter().filter_map(|(from, to)| seconds_between(*from, *to));
      step.seconds = (!seen.times.is_empty()).then(|| times.sum());
      step.output = String::from_utf8_lossy(&seen.output).trim_end().to_string();
      (seen.first, step)
    })
    .collect();
  // Those that never began go last.
  steps.sort_by_key(|(first, _)| (first.is_none(), *first));
  steps.into_iter().map(|(_, step)| step).collect()
}

impl DockerClient {
  async fn history(&self, arguments: &[&str]) -> Result<std::process::Output> {
    let mut command = tokio::process::Command::from(self.buildx()?);
    let command = command.arg("history").args(arguments).kill_on_drop(true);
    let output = command.output().await.context("couldn't run buildx")?;
    if output.status.success() {
      return Ok(output);
    }
    let why = String::from_utf8_lossy(&output.stderr);
    if why.contains("unknown command") {
      bail!("This version of buildx keeps no history. Update it to see builds");
    }
    bail!("{}", why.trim().trim_start_matches("ERROR: "))
  }

  /// Newest first.
  pub async fn list_builds(&self) -> Result<Vec<BuildRecord>> {
    let output = self.history(&["ls", "--no-trunc", "--format", "json"]).await?;
    let mut builds = parse_list(&String::from_utf8_lossy(&output.stdout))?;
    builds.sort_by_key(|build| std::cmp::Reverse(build.started));
    Ok(builds)
  }

  pub async fn inspect_build(&self, id: &str) -> Result<BuildDetails> {
    let (inspect, logs) = (
      ["inspect", "--format", "json", id],
      ["logs", "--progress", "rawjson", id],
    );
    let (details, progress) = futures::try_join!(self.history(&inspect), self.history(&logs))?;
    let mut details = parse_details(&String::from_utf8_lossy(&details.stdout))?;
    // Progress is written like that of a build that runs, as a message.
    details.steps = parse_steps(&String::from_utf8_lossy(&progress.stderr));
    if details.steps.is_empty() {
      details.steps = parse_steps(&String::from_utf8_lossy(&progress.stdout));
    }
    Ok(details)
  }

  /// All that was printed.
  pub async fn build_log(&self, id: &str) -> Result<String> {
    let output = self.history(&["logs", "--progress", "plain", id]).await?;
    let [printed, messages] = [&output.stdout, &output.stderr].map(|text| String::from_utf8_lossy(text));
    Ok(format!("{printed}{messages}"))
  }

  /// Forget a build. What it made stays.
  pub async fn remove_build(&self, id: &str) -> Result<()> {
    self.history(&["rm", id]).await.map(drop)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn lists_say_how_builds_went() {
    let output = r#"{"cached_steps":1,"completed_at":"2026-12-26T02:50:27.5Z","created_at":"2026-12-26T02:50:25Z","name":"app","ref":"default/default/abc","status":"Error","total_steps":5}
{"created_at":"2026-12-26T02:50:25Z","name":"web","ref":"x/y/def","status":"Running"}
"#;
    let builds = parse_list(output).unwrap();
    assert_eq!((builds[0].id.as_str(), builds[0].status), ("abc", BuildStatus::Failed));
    assert_eq!(builds[0].seconds(), Some(2.5));
    assert_eq!((builds[1].status, builds[1].seconds()), (BuildStatus::Running, None));
    assert_eq!(parse_list("\n").unwrap(), []);
  }

  #[test]
  fn details_have_the_line_that_failed() {
    let sources =
      BASE64_STANDARD.encode("Bad:2\n-----\n   1 |     FROM busybox\n   2 | >>> RUN false\n   3 |     \n-----\n");
    let output = serde_json::json!({
      "Context": "/src/app",
      "Dockerfile": "Bad",
      "Error": { "Message": "exit code: 1", "Sources": sources },
      "BuildArgs": [{ "Name": "A", "Value": "b c" }],
      "Materials": [{ "URI": "pkg:docker/busybox@stable?platform=linux%2Farm64" }, { "URI": "https://example.com/x" }],
    });
    let details = parse_details(&output.to_string()).unwrap();
    assert_eq!(details.error.as_deref(), Some("exit code: 1"));
    assert_eq!(
      details.error_source,
      "   1 |     FROM busybox\n   2 | >>> RUN false\n   3 |"
    );
    assert_eq!(details.arguments, [("A".to_string(), "b c".to_string())]);
    assert_eq!(details.base_images, ["busybox:stable"]);
  }

  #[test]
  fn steps_are_in_order_with_their_time_and_output() {
    let output = [
      r#"{"vertexes":[{"digest":"b","name":"[2/2] RUN make"},{"digest":"a","name":"[1/2] FROM x"},{"digest":"c","name":"never"}]}"#,
      r#"{"vertexes":[{"digest":"a","name":"[1/2] FROM x","started":"2026-01-01T00:00:00Z","completed":"2026-01-01T00:00:01Z","cached":true}]}"#,
      r#"{"vertexes":[{"digest":"b","started":"2026-01-01T00:00:02Z"}]}"#,
      r#"{"logs":[{"vertex":"b","data":"b25l"},{"vertex":"b","data":"IHR3bwo="}]}"#,
      r#"{"vertexes":[{"digest":"b","started":"2026-01-01T00:00:02Z","completed":"2026-01-01T00:00:03Z"}]}"#,
      r#"{"vertexes":[{"digest":"b","started":"2026-01-01T00:00:04Z","completed":"2026-01-01T00:00:04.5Z","error":"exit 1"}]}"#,
      "not json",
    ];
    let steps = parse_steps(&output.join("\n"));
    let names: Vec<_> = steps.iter().map(|step| step.name.as_str()).collect();
    assert_eq!(names, ["[1/2] FROM x", "[2/2] RUN make", "never"]);
    assert!(steps[0].is_cached);
    assert_eq!((steps[1].seconds, steps[1].output.as_str()), (Some(1.5), "one two"));
    assert_eq!(steps[1].error.as_deref(), Some("exit 1"));
    assert_eq!(steps[2].seconds, None);
  }
}
