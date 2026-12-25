//! One way to finish a user-requested action: close its task, tell the user
//! how it went, and refresh what it changed.

use gpui_kit::{App, Task};
use tokio::task::JoinError;

use super::core::{DispatcherEvent, dispatcher};
use super::task_manager::end_task;

/// Like [`finish_operation`], for callers that also act on failure:
/// `on_finish` receives `None` when the work failed.
pub fn finish_operation_with<T: 'static>(
  cx: &mut App,
  task_id: u64,
  work: Task<Result<anyhow::Result<T>, JoinError>>,
  success: impl Into<String>,
  failure: impl Into<String>,
  on_finish: impl FnOnce(Option<T>, &mut App) + 'static,
) {
  let (success, failure) = (success.into(), failure.into());
  cx.spawn(async move |cx| {
    let result = work.await.unwrap_or_else(|e| Err(e.into()));
    cx.update(|cx| match result {
      Ok(value) => {
        end_task(cx, task_id);
        notify(cx, DispatcherEvent::TaskCompleted { message: success });
        on_finish(Some(value), cx);
      }
      Err(err) => {
        // `{:#}` includes the underlying causes, which say what to fix.
        end_task(cx, task_id);
        notify(
          cx,
          DispatcherEvent::TaskFailed {
            error: format!("{failure}: {err:#}"),
          },
        );
        on_finish(None, cx);
      }
    });
  })
  .detach();
}

/// Report the outcome of `work`. `on_success` runs after the task is closed
/// and the notification is sent. `failure` is what could not be done, such as
/// `Failed to delete pod 'web'`; the cause is appended.
pub fn finish_operation<T: 'static>(
  cx: &mut App,
  task_id: u64,
  work: Task<Result<anyhow::Result<T>, JoinError>>,
  success: impl Into<String>,
  failure: impl Into<String>,
  on_success: impl FnOnce(T, &mut App) + 'static,
) {
  finish_operation_with(cx, task_id, work, success, failure, |value, cx| {
    if let Some(value) = value {
      on_success(value, cx);
    }
  });
}

/// Tell the user about something that failed before there was a task for it.
pub fn report_failure(error: String, cx: &mut App) {
  notify(cx, DispatcherEvent::TaskFailed { error });
}

pub fn report_success(message: String, cx: &mut App) {
  notify(cx, DispatcherEvent::TaskCompleted { message });
}

fn notify(cx: &mut App, event: DispatcherEvent) {
  dispatcher(cx).update(cx, |_, cx| cx.emit(event));
}
