//! What runs in a container, a machine or on this computer, as `ps` tells it.

/// What to ask `ps` for. Linux and macOS both know these.
pub const PS_ARGS: &str = "-axo pid,ppid,user,pcpu,rss,etime,args";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Process {
  pub pid: u32,
  pub parent: u32,
  pub user: String,
  /// Share of one processor in percent. Linux averages it since the start.
  pub cpu: Option<f64>,
  /// Bytes in memory.
  pub memory: Option<u64>,
  /// Seconds since it started.
  pub age: Option<i64>,
  pub command: String,
}

/// Such as `3-04:05:06`, `04:05:06` or `05:06`.
fn parse_age(text: &str) -> Option<i64> {
  let (days, clock) = match text.split_once('-') {
    Some((days, clock)) => (days.parse::<i64>().ok()?, clock),
    None => (0, text),
  };
  let mut seconds = 0;
  for part in clock.split(':') {
    seconds = seconds * 60 + part.parse::<i64>().ok()?;
  }
  Some(days * 86_400 + seconds)
}

impl Process {
  /// `None` for rows without a process id.
  pub fn from_columns(titles: &[impl AsRef<str>], row: &[impl AsRef<str>]) -> Option<Self> {
    let mut process = Self::default();
    for (title, value) in titles.iter().zip(row) {
      let value = value.as_ref().trim();
      match title.as_ref().trim() {
        "PID" => process.pid = value.parse().ok()?,
        "PPID" => process.parent = value.parse().unwrap_or_default(),
        "USER" | "UID" => process.user = value.to_string(),
        "%CPU" => process.cpu = value.parse().ok(),
        "RSS" => process.memory = value.parse::<u64>().ok().map(|kib| kib * 1024),
        "ELAPSED" => process.age = parse_age(value),
        "COMMAND" | "CMD" | "ARGS" => process.command = value.to_string(),
        _ => {}
      }
    }
    (process.pid > 0).then_some(process)
  }

  /// The program it runs, without where that is or what it was given.
  pub fn program(&self) -> &str {
    let is_title = self.command.starts_with('[') || self.command.contains(": ");
    if is_title {
      return &self.command;
    }
    let path = self.command.split_whitespace().next().unwrap_or_default();
    path.rsplit('/').next().unwrap_or(path)
  }
}

/// Read what `ps` prints, whose last column may have spaces in it.
pub fn parse(output: &str) -> Vec<Process> {
  let mut lines = output.lines();
  let titles: Vec<&str> = lines.next().unwrap_or_default().split_whitespace().collect();
  let row = |line: &str| {
    let mut rest = line.trim();
    let mut row = Vec::with_capacity(titles.len());
    while row.len() + 1 < titles.len() {
      let (value, after) = rest.split_once(char::is_whitespace)?;
      row.push(value.to_string());
      rest = after.trim_start();
    }
    row.push(rest.to_string());
    Process::from_columns(&titles, &row)
  };
  lines.filter_map(row).collect()
}

/// The processes of this computer.
pub fn list_here() -> anyhow::Result<Vec<Process>> {
  let output = std::process::Command::new("ps")
    .args(PS_ARGS.split_whitespace())
    .output()?;
  anyhow::ensure!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr).trim()
  );
  Ok(parse(&String::from_utf8_lossy(&output.stdout)))
}

/// Ask a process of this computer to end, or end it.
pub fn end_here(pid: u32, by_force: bool) -> anyhow::Result<()> {
  let output = std::process::Command::new("kill")
    .args([signal(by_force), &pid.to_string()])
    .output()?;
  anyhow::ensure!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr).trim()
  );
  Ok(())
}

pub(crate) const fn signal(by_force: bool) -> &'static str {
  if by_force { "-KILL" } else { "-TERM" }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn commands_keep_their_spaces() {
    let output = "  PID  PPID USER     %CPU   RSS     ELAPSED COMMAND\n\
                  \x20   1     0 root      0.3 12420  3-04:05:06 nginx: master process nginx -g daemon off;\n\
                  \x20 208     1 nobody    0.0   904       05:06 /usr/bin/tail  -f /var/log/üñí\n";
    let processes = parse(output);
    assert_eq!(processes.len(), 2);
    assert_eq!(processes[0].command, "nginx: master process nginx -g daemon off;");
    assert_eq!(processes[0].memory, Some(12_420 * 1024));
    assert_eq!(processes[0].age, Some(3 * 86_400 + 4 * 3600 + 5 * 60 + 6));
    assert_eq!(processes[1].command, "/usr/bin/tail  -f /var/log/üñí");
    assert_eq!((processes[1].parent, processes[1].age), (1, Some(306)));
  }

  #[test]
  fn columns_go_by_their_titles() {
    let titles = ["UID", "PID", "PPID", "C", "STIME", "TTY", "TIME", "CMD"];
    let row = ["root", "42", "7", "0", "10:00", "?", "00:00:01", "sleep 5"];
    let process = Process::from_columns(&titles, &row).unwrap();
    assert_eq!((process.pid, process.parent, process.cpu), (42, 7, None));
    assert_eq!(process.command, "sleep 5");
    assert_eq!(Process::from_columns(&["CMD"], &["sleep"]), None);
  }

  #[test]
  fn programs_are_named_without_their_path() {
    let program = |command: &str| {
      let process = Process {
        command: command.into(),
        ..Default::default()
      };
      process.program().to_string()
    };
    assert_eq!(program("/usr/bin/tail -f /var/log/x"), "tail");
    assert_eq!(program("nginx: worker process"), "nginx: worker process");
    assert_eq!(program("[kworker/0:1]"), "[kworker/0:1]");
  }

  #[cfg(unix)]
  #[test]
  fn this_test_is_among_the_processes_here() {
    let processes = list_here().unwrap();
    let own = processes.iter().find(|process| process.pid == std::process::id());
    assert!(own.unwrap().memory.unwrap() > 0);
  }
}
