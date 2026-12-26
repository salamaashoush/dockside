//! Reaching ports inside a cluster from this computer.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use dockside_core::kubernetes::{ForwardTarget, NamedPort};
use gpui_kit::{App, Task};

use crate::services::{current_session, end_task, report_failure, report_success, start_task, with_cluster};
use crate::state::{Forward, ObjectRef, StateChanged, docker_state};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn target(object: &ObjectRef) -> ForwardTarget {
  ForwardTarget {
    kind: object.kind,
    name: object.name.clone(),
    namespace: object.namespace.clone(),
  }
}

/// The ports `object` offers, with their names.
pub fn ports_of(object: &ObjectRef, cx: &mut App) -> Task<anyhow::Result<Vec<NamedPort>>> {
  let target = target(object);
  let ports = with_cluster(cx, move |client| async move { client.ports_of(&target).await });
  cx.spawn(async move |_| ports.await?)
}

/// Listen on this computer for `port` of `object`. Without `local`, on the
/// same port if it is free.
pub fn start_forward(object: ObjectRef, port: u16, local: Option<u16>, cx: &mut App) {
  let task = start_task(cx, format!("Forwarding port {port} of {}", object.name));
  let target = target(&object);
  let cluster = current_session(cx).context.unwrap_or_default();
  let forward = with_cluster(
    cx,
    move |client| async move { client.forward(target, port, local).await },
  );
  cx.spawn(async move |cx| {
    let result = forward.await.unwrap_or_else(|err| Err(err.into()));
    cx.update(|cx| {
      end_task(cx, task);
      match result {
        Ok(connection) => {
          let message = format!("{} is at localhost:{}", object.name, connection.address().port());
          docker_state(cx).update(cx, |state, cx| {
            state.forwards.push(Forward {
              id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
              object,
              cluster,
              port,
              connection: Arc::new(connection),
            });
            cx.emit(StateChanged::ForwardsUpdated);
          });
          report_success(message, cx);
        }
        Err(err) => report_failure(format!("Couldn't forward port {port} of {}: {err:#}", object.name), cx),
      }
    });
  })
  .detach();
}

pub fn stop_forwards(ids: &[u64], cx: &mut App) {
  docker_state(cx).update(cx, |state, cx| {
    state.forwards.retain(|forward| !ids.contains(&forward.id));
    cx.emit(StateChanged::ForwardsUpdated);
  });
}
