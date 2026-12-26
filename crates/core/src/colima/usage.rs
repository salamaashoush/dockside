use std::collections::HashSet;

/// Prints [`UsageReader`]'s input every two seconds until it is stopped. One
/// connection for all samples, since opening one takes longer than sampling.
pub const USAGE_SCRIPT: &str = "\
while :; do
  head -n 1 /proc/stat
  grep -E '^Mem(Total|Available):' /proc/meminfo
  echo \"load $(cat /proc/loadavg)\"
  df -B1 --output=source,size,used,target / /var/lib/docker /var/lib/containerd 2>/dev/null | tail -n +2
  echo end
  sleep 2
done";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MachineUsage {
  /// Share of all processors since the sample before, in percent. The first
  /// sample has nothing to be compared with.
  pub cpu_percent: Option<f64>,
  /// Processes running or waiting to, averaged over one, five and fifteen
  /// minutes.
  pub load: [f64; 3],
  pub memory_used: u64,
  pub memory_total: u64,
  pub disks: Vec<DiskUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskUsage {
  pub mounted_on: String,
  pub used: u64,
  pub total: u64,
}

/// Turns the lines of [`USAGE_SCRIPT`] into samples.
#[derive(Debug, Default)]
pub struct UsageReader {
  /// Busy and total processor time so far.
  ticks: Option<(u64, u64)>,
  available: u64,
  devices: HashSet<String>,
  sample: MachineUsage,
}

impl UsageReader {
  /// The sample, once its last line is in.
  pub fn read(&mut self, line: &str) -> Option<MachineUsage> {
    let mut words = line.split_whitespace();
    let number = |word: Option<&str>| word.and_then(|word| word.parse::<u64>().ok()).unwrap_or(0);
    match words.next()? {
      "cpu" => {
        let ticks: Vec<u64> = words.map(|word| number(Some(word))).collect();
        // Guest time, which comes last, is already part of user time.
        let total: u64 = ticks.iter().take(8).sum();
        let idle: u64 = ticks.iter().skip(3).take(2).sum();
        let now = (total.saturating_sub(idle), total);
        self.sample.cpu_percent = self.ticks.replace(now).and_then(|before| percent(before, now));
      }
      "MemTotal:" => self.sample.memory_total = number(words.next()) * 1024,
      "MemAvailable:" => self.available = number(words.next()) * 1024,
      "load" => {
        for (load, word) in self.sample.load.iter_mut().zip(words) {
          *load = word.parse().unwrap_or(0.);
        }
      }
      "end" => {
        let mut sample = std::mem::take(&mut self.sample);
        sample.memory_used = sample.memory_total.saturating_sub(self.available);
        self.devices.clear();
        return Some(sample);
      }
      device => {
        let (total, used) = (words.next()?.parse().ok()?, number(words.next()));
        // Several folders can be on one disk.
        if self.devices.insert(device.to_string()) {
          self.sample.disks.push(DiskUsage {
            mounted_on: words.next()?.to_string(),
            used,
            total,
          });
        }
      }
    }
    None
  }
}

#[allow(clippy::cast_precision_loss, reason = "a percentage for display")]
fn percent(before: (u64, u64), now: (u64, u64)) -> Option<f64> {
  let (busy, total) = (now.0.saturating_sub(before.0), now.1.saturating_sub(before.1));
  (total > 0).then_some(busy as f64 / total as f64 * 100.)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn samples_are_read_from_the_script() {
    let mut reader = UsageReader::default();
    let first = "\
cpu  100 0 100 700 100 0 0 0 0 0
MemTotal:        4000 kB
MemAvailable:    3000 kB
load 0.11 0.13 0.18 1/409 42133
/dev/vda1 19682557952 1584054272 /
/dev/vdb1 20955348992 1293774848 /var/lib/docker
/dev/vdb1 20955348992 1293774848 /var/lib/containerd
end";
    let mut samples = first.lines().filter_map(|line| reader.read(line));
    let sample = samples.next().unwrap();
    assert_eq!(sample.cpu_percent, None);
    assert_eq!((sample.memory_used, sample.memory_total), (1000 * 1024, 4000 * 1024));
    assert!((sample.load[2] - 0.18).abs() < f64::EPSILON);
    let mounts: Vec<_> = sample.disks.iter().map(|disk| disk.mounted_on.as_str()).collect();
    assert_eq!(mounts, ["/", "/var/lib/docker"]);
    assert_eq!(sample.disks[1].used, 1_293_774_848);

    assert_eq!(reader.read("cpu  150 0 100 750 100 0 0 0 0 0"), None);
    let sample = reader.read("end").unwrap();
    assert!((sample.cpu_percent.unwrap() - 50.).abs() < f64::EPSILON);
    assert_eq!(sample.disks, []);
  }
}
