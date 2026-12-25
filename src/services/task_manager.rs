//! What Dockside is doing right now, shown along the bottom of the window.

use std::collections::BTreeMap;

use gpui_kit::{App, AppContext, Entity, Global};

#[derive(Debug, Clone, PartialEq)]
pub struct Task {
  pub description: String,
  /// The step it is at, in the words of whatever does the work.
  pub status: Option<String>,
  /// From 0 to 1, if that is known.
  pub progress: Option<f32>,
}

/// Tasks that haven't ended, oldest first.
#[derive(Default)]
pub struct TaskManager {
  tasks: BTreeMap<u64, Task>,
  last_id: u64,
}

impl TaskManager {
  fn start(&mut self, description: String) -> u64 {
    self.last_id += 1;
    let task = Task {
      description,
      status: None,
      progress: None,
    };
    self.tasks.insert(self.last_id, task);
    self.last_id
  }

  fn update(&mut self, id: u64, progress: Option<f32>, status: String) {
    if let Some(task) = self.tasks.get_mut(&id) {
      task.progress = progress.map(|progress| progress.clamp(0., 1.));
      task.status = Some(status);
    }
  }

  pub fn running(&self) -> impl ExactSizeIterator<Item = &Task> {
    self.tasks.values()
  }
}

struct GlobalTaskManager(Entity<TaskManager>);

impl Global for GlobalTaskManager {}

pub fn init_task_manager(cx: &mut App) {
  let manager = cx.new(|_| TaskManager::default());
  cx.set_global(GlobalTaskManager(manager));
}

pub fn task_manager(cx: &App) -> Entity<TaskManager> {
  cx.global::<GlobalTaskManager>().0.clone()
}

pub fn start_task(cx: &mut App, description: impl Into<String>) -> u64 {
  task_manager(cx).update(cx, |tasks, cx| {
    cx.notify();
    tasks.start(description.into())
  })
}

/// Say how far a task is. `progress` is `None` when nobody can tell.
pub fn set_task_progress(cx: &mut App, id: u64, progress: Option<f32>, status: String) {
  task_manager(cx).update(cx, |tasks, cx| {
    tasks.update(id, progress, status);
    cx.notify();
  });
}

pub fn end_task(cx: &mut App, id: u64) {
  task_manager(cx).update(cx, |tasks, cx| {
    tasks.tasks.remove(&id);
    cx.notify();
  });
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn tasks_are_listed_in_the_order_they_started() {
    let mut tasks = TaskManager::default();
    let ids: Vec<u64> = (0..20).map(|n| tasks.start(n.to_string())).collect();
    tasks.tasks.remove(&ids[3]);
    let names: Vec<&str> = tasks.running().map(|task| task.description.as_str()).collect();
    assert_eq!(names[..5], ["0", "1", "2", "4", "5"]);
  }

  #[test]
  fn progress_stays_within_the_bar() {
    let mut tasks = TaskManager::default();
    let id = tasks.start("Pulling".into());
    tasks.update(id, Some(1.5), "Extracting".into());
    // One that has ended meanwhile is left alone.
    tasks.update(id + 1, Some(0.5), "Late".into());
    let task = tasks.running().next().unwrap();
    assert_eq!((task.progress, task.status.as_deref()), (Some(1.), Some("Extracting")));
  }
}
