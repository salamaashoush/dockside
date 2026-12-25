// Allow precision loss for display formatting of byte sizes and percentages
#![allow(clippy::cast_precision_loss)]

use std::collections::HashMap;
use std::time::Instant;

use anyhow::Result;
use bollard::query_parameters::StatsOptions;
use futures::StreamExt;
use serde::{Deserialize, Serialize};

use super::{ContainerState, DockerClient};

/// Container resource statistics
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContainerStats {
  pub id: String,
  pub name: String,
  pub cpu_percent: f64,
  pub memory_usage: u64,
  pub memory_limit: u64,
  pub memory_percent: f64,
  pub network_rx: u64,
  pub network_tx: u64,
  pub block_read: u64,
  pub block_write: u64,
  /// Raw cumulative counters; `StatsSampler` turns two samples into rates.
  pub cpu_total_usage: u64,
  pub system_cpu_usage: u64,
  pub online_cpus: u32,
}

/// Per-second usage between two consecutive samples of one container.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StatsRate {
  pub cpu_percent: f64,
  pub network_bytes_per_sec: f64,
  pub disk_bytes_per_sec: f64,
}

struct Sample {
  cpu_total: u64,
  system_cpu: u64,
  network: u64,
  disk: u64,
  at: Instant,
}

/// Docker reports CPU, network and block I/O as counters since container
/// start, and a one-shot stats call carries no previous sample. Rates need
/// the delta between our own consecutive polls, kept here per container.
#[derive(Default)]
pub struct StatsSampler {
  prev: HashMap<String, Sample>,
}

impl StatsSampler {
  /// Record `stats` and return the rate since the previous sample of the
  /// same container, or `None` on its first sample.
  pub fn sample(&mut self, stats: &ContainerStats) -> Option<StatsRate> {
    self.sample_at(stats, Instant::now())
  }

  pub fn sample_at(&mut self, stats: &ContainerStats, at: Instant) -> Option<StatsRate> {
    let next = Sample {
      cpu_total: stats.cpu_total_usage,
      system_cpu: stats.system_cpu_usage,
      network: stats.network_rx + stats.network_tx,
      disk: stats.block_read + stats.block_write,
      at,
    };
    let prev = self.prev.insert(stats.id.clone(), next)?;
    let next = &self.prev[&stats.id];

    let secs = next.at.duration_since(prev.at).as_secs_f64();
    if secs <= 0.0 {
      return None;
    }
    let cpu_delta = next.cpu_total.saturating_sub(prev.cpu_total) as f64;
    let system_delta = next.system_cpu.saturating_sub(prev.system_cpu) as f64;
    let cpu_percent = if system_delta > 0.0 {
      cpu_delta / system_delta * f64::from(stats.online_cpus.max(1)) * 100.0
    } else {
      0.0
    };
    // A counter going backwards means the container restarted.
    let per_sec = |now: u64, before: u64| now.checked_sub(before).map_or(0.0, |d| d as f64 / secs);
    Some(StatsRate {
      cpu_percent,
      network_bytes_per_sec: per_sec(next.network, prev.network),
      disk_bytes_per_sec: per_sec(next.disk, prev.disk),
    })
  }

  /// Forget containers that are no longer reported.
  pub fn retain(&mut self, alive: impl Fn(&str) -> bool) {
    self.prev.retain(|id, _| alive(id));
  }
}

pub fn format_rate(bytes_per_sec: f64) -> String {
  #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
  let bytes = bytes_per_sec.max(0.0).round() as u64;
  format!("{}/s", format_bytes(bytes))
}

impl ContainerStats {
  pub fn display_memory(&self) -> String {
    format_bytes(self.memory_usage)
  }
}

pub fn format_bytes(bytes: u64) -> String {
  const KB: u64 = 1024;
  const MB: u64 = KB * 1024;
  const GB: u64 = MB * 1024;

  if bytes >= GB {
    format!("{:.1} GB", bytes as f64 / GB as f64)
  } else if bytes >= MB {
    format!("{:.1} MB", bytes as f64 / MB as f64)
  } else if bytes >= KB {
    format!("{:.0} KB", bytes as f64 / KB as f64)
  } else {
    format!("{bytes} B")
  }
}

/// Aggregate stats across all containers
#[derive(Debug, Clone, Default)]
pub struct AggregateStats {
  pub total_cpu_percent: f64,
  pub total_memory: u64,
  pub total_network_rx: u64,
  pub total_network_tx: u64,
  pub total_block_read: u64,
  pub total_block_write: u64,
  pub container_stats: Vec<ContainerStats>,
}

impl AggregateStats {
  pub fn display_total_memory(&self) -> String {
    format_bytes(self.total_memory)
  }
}

impl DockerClient {
  /// Get stats for a single container (one-shot, not streaming)
  pub async fn get_container_stats(&self, container_id: &str) -> Result<ContainerStats> {
    let docker = self.client()?;

    let options = StatsOptions {
      stream: false,
      one_shot: true,
    };

    let mut stream = docker.stats(container_id, Some(options));

    if let Some(result) = stream.next().await {
      let stats = result?;

      // Calculate CPU percentage
      let cpu_stats = stats.cpu_stats.as_ref();
      let precpu_stats = stats.precpu_stats.as_ref();

      let cpu_delta = cpu_stats
        .and_then(|s| s.cpu_usage.as_ref())
        .and_then(|u| u.total_usage)
        .unwrap_or(0)
        .saturating_sub(
          precpu_stats
            .and_then(|s| s.cpu_usage.as_ref())
            .and_then(|u| u.total_usage)
            .unwrap_or(0),
        );
      let system_delta = cpu_stats
        .and_then(|s| s.system_cpu_usage)
        .unwrap_or(0)
        .saturating_sub(precpu_stats.and_then(|s| s.system_cpu_usage).unwrap_or(0));

      let cpu_percent = if system_delta > 0 && cpu_delta > 0 {
        let num_cpus = f64::from(cpu_stats.and_then(|s| s.online_cpus).unwrap_or(1));
        (cpu_delta as f64 / system_delta as f64) * num_cpus * 100.0
      } else {
        0.0
      };

      // Memory stats
      let memory_stats = stats.memory_stats.as_ref();
      let memory_usage = memory_stats.and_then(|s| s.usage).unwrap_or(0);
      let memory_limit = memory_stats.and_then(|s| s.limit).unwrap_or(1);
      let memory_percent = if memory_limit > 0 {
        (memory_usage as f64 / memory_limit as f64) * 100.0
      } else {
        0.0
      };

      // Network stats (aggregate all interfaces)
      let (network_rx, network_tx) = if let Some(networks) = &stats.networks {
        networks.values().fold((0u64, 0u64), |(rx, tx), net| {
          (rx + net.rx_bytes.unwrap_or(0), tx + net.tx_bytes.unwrap_or(0))
        })
      } else {
        (0, 0)
      };

      // Block I/O stats
      let (block_read, block_write) = stats
        .blkio_stats
        .as_ref()
        .and_then(|s| s.io_service_bytes_recursive.as_ref())
        .map_or((0, 0), |entries| {
          entries.iter().fold((0u64, 0u64), |(read, write), entry| {
            let op = entry.op.as_deref().unwrap_or("");
            let value = entry.value.unwrap_or(0);
            match op {
              "read" | "Read" => (read + value, write),
              "write" | "Write" => (read, write + value),
              _ => (read, write),
            }
          })
        });

      // Clean up the name (remove leading /)
      let name = stats
        .name
        .as_deref()
        .map_or("", |n| n.trim_start_matches('/'))
        .to_string();

      Ok(ContainerStats {
        id: stats.id.unwrap_or_default(),
        name,
        cpu_percent,
        memory_usage,
        memory_limit,
        memory_percent,
        network_rx,
        network_tx,
        block_read,
        block_write,
        cpu_total_usage: cpu_stats
          .and_then(|s| s.cpu_usage.as_ref())
          .and_then(|u| u.total_usage)
          .unwrap_or(0),
        system_cpu_usage: cpu_stats.and_then(|s| s.system_cpu_usage).unwrap_or(0),
        online_cpus: cpu_stats.and_then(|s| s.online_cpus).unwrap_or(1),
      })
    } else {
      Err(anyhow::anyhow!("No stats available for container"))
    }
  }

  /// Get stats for all running containers, fetched concurrently.
  pub async fn get_all_container_stats(&self) -> Result<AggregateStats> {
    let containers = self.list_containers(true).await?;
    let running: Vec<_> = containers
      .into_iter()
      .filter(|c| c.state == ContainerState::Running)
      .collect();
    let fetched = futures::future::join_all(running.iter().map(|c| self.get_container_stats(&c.id))).await;

    let mut aggregate = AggregateStats::default();
    let mut stats_list = Vec::new();
    for (container, result) in running.iter().zip(fetched) {
      // A container that stopped between list and stats is skipped.
      let Ok(mut stats) = result else { continue };
      if stats.name.is_empty() {
        container.name.clone_into(&mut stats.name);
      }
      aggregate.total_cpu_percent += stats.cpu_percent;
      aggregate.total_memory += stats.memory_usage;
      aggregate.total_network_rx += stats.network_rx;
      aggregate.total_network_tx += stats.network_tx;
      aggregate.total_block_read += stats.block_read;
      aggregate.total_block_write += stats.block_write;
      stats_list.push(stats);
    }

    aggregate.container_stats = stats_list;
    Ok(aggregate)
  }
}

#[cfg(test)]
mod tests {
  use std::time::Duration;

  use super::*;

  fn stats(cpu_total: u64, system_cpu: u64, net: u64, disk: u64) -> ContainerStats {
    ContainerStats {
      id: "c1".to_string(),
      cpu_total_usage: cpu_total,
      system_cpu_usage: system_cpu,
      online_cpus: 4,
      network_rx: net,
      block_read: disk,
      ..Default::default()
    }
  }

  #[test]
  fn sampler_reports_rates_between_samples() {
    let mut sampler = StatsSampler::default();
    let t0 = Instant::now();
    assert_eq!(sampler.sample_at(&stats(1_000, 100_000, 1_000, 0), t0), None);

    let rate = sampler
      .sample_at(&stats(6_000, 200_000, 3_000, 4_096), t0 + Duration::from_secs(2))
      .unwrap();
    // 5k of 100k system ticks across 4 CPUs is 20%.
    assert!((rate.cpu_percent - 20.0).abs() < 1e-9);
    assert!((rate.network_bytes_per_sec - 1_000.0).abs() < 1e-9);
    assert!((rate.disk_bytes_per_sec - 2_048.0).abs() < 1e-9);
  }

  #[test]
  fn sampler_treats_counter_reset_as_zero_rate() {
    let mut sampler = StatsSampler::default();
    let t0 = Instant::now();
    sampler.sample_at(&stats(5_000, 100_000, 9_000, 9_000), t0);
    let rate = sampler
      .sample_at(&stats(100, 200_000, 10, 10), t0 + Duration::from_secs(1))
      .unwrap();
    assert!(rate.network_bytes_per_sec.abs() < f64::EPSILON);
    assert!(rate.disk_bytes_per_sec.abs() < f64::EPSILON);
  }
}
