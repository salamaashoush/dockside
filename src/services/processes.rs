//! The processes of containers, machines and this computer.

use dockside_core::colima::ColimaClient;
use dockside_core::processes::{self, Process};
use gpui_kit::{App, Task};

use super::{ask_docker, report_failure};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessPlace {
  Container(String),
  Machine(String),
  Here,
}

pub fn list_processes(place: &ProcessPlace, cx: &mut App) -> Task<anyhow::Result<Vec<Process>>> {
  match place.clone() {
    ProcessPlace::Container(id) => ask_docker(cx, move |docker| async move { docker.list_processes(&id).await }),
    ProcessPlace::Machine(name) => cx
      .background_executor()
      .spawn(async move { ColimaClient::list_processes(&name) }),
    ProcessPlace::Here => cx.background_executor().spawn(async { processes::list_here() }),
  }
}

/// Ask a process to end, or end it without asking.
pub fn end_process(place: &ProcessPlace, process: &Process, by_force: bool, cx: &mut App) {
  let pid = process.pid;
  let failure = format!("Couldn't end {}", process.program());
  let work = match place.clone() {
    ProcessPlace::Container(_) => {
      let signal = if by_force { "KILL" } else { "TERM" };
      ask_docker(
        cx,
        move |docker| async move { docker.signal_process(pid, signal).await },
      )
    }
    ProcessPlace::Machine(name) => cx
      .background_executor()
      .spawn(async move { ColimaClient::end_process(&name, pid, by_force) }),
    ProcessPlace::Here => cx
      .background_executor()
      .spawn(async move { processes::end_here(pid, by_force) }),
  };
  cx.spawn(async move |cx| {
    if let Err(err) = work.await {
      cx.update(|cx| report_failure(format!("{failure}: {err:#}"), cx));
    }
  })
  .detach();
}
