//! Against a real Colima machine that runs Docker, named by
//! `DOCKSIDE_TEST_MACHINE`.

use std::time::Duration;

use dockside_core::colima::{ColimaClient, USAGE_SCRIPT, UsageReader};

fn processes(machine: &str, marker: &str) -> usize {
  let output = ColimaClient::run_command(machine, "ps ax -o args").unwrap();
  output.lines().filter(|line| line.contains(marker)).count()
}

#[tokio::test]
async fn following_stops_inside_the_machine_too() {
  let Ok(machine) = std::env::var("DOCKSIDE_TEST_MACHINE") else {
    return;
  };
  let marker = "dockside-follow-test";
  let script = format!("exec tail -f /dev/null --pid=1 -s 1 /tmp/{marker}");
  ColimaClient::run_command(&machine, &format!("echo ready > /tmp/{marker}")).unwrap();
  let (ready, mut is_ready) = tokio::sync::mpsc::unbounded_channel();
  let following = {
    let machine = machine.clone();
    tokio::spawn(async move { ColimaClient::follow(&machine, &script, |line| drop(ready.send(line))).await })
  };
  while !is_ready.recv().await.unwrap().contains("ready") {}
  assert_ne!(processes(&machine, marker), 0);

  following.abort();
  tokio::time::sleep(Duration::from_secs(2)).await;
  assert_eq!(processes(&machine, marker), 0);
  ColimaClient::run_command(&machine, &format!("rm /tmp/{marker}")).unwrap();
}

#[tokio::test]
async fn usage_is_measured_and_details_are_read() {
  let Ok(machine) = std::env::var("DOCKSIDE_TEST_MACHINE") else {
    return;
  };
  let listed = ColimaClient::list().unwrap();
  let listed = listed.iter().find(|vm| vm.name == machine).unwrap();
  assert!(listed.status.is_running());
  assert!(listed.docker_socket.is_some());
  assert_ne!(ColimaClient::get_os_info(&machine).unwrap().kernel, "");

  let mut reader = UsageReader::default();
  let mut samples = Vec::new();
  let measuring = ColimaClient::follow(&machine, USAGE_SCRIPT, |line| samples.extend(reader.read(&line)));
  tokio::time::timeout(Duration::from_secs(8), measuring)
    .await
    .unwrap_err();
  let last = samples.last().unwrap();
  assert!(last.cpu_percent.is_some());
  assert!(last.memory_used > 0 && last.memory_used < last.memory_total);
  assert_eq!(last.disks.len(), 2);
}
