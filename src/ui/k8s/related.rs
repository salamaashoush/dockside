use dockside_core::kubernetes::{ClusterObject, CronJobInfo, PodInfo, PodSelector, PvcInfo};
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::{App, Context, FontWeight, Render, SharedString, Subscription, Window, div, prelude::*};

use super::ObjectScreen;
use super::pods::pod_tone;
use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, ObjectRef, docker_state};
use crate::ui::components::{Tone, status_dot};
use crate::ui::resource::{Item, Pane, message, pane_scroll};

/// A line in a [`RelatedPane`] that opens the object it names.
pub(super) struct RelatedRow {
  object: ObjectRef,
  status: SharedString,
  tone: Tone,
  meta: SharedString,
}

type FindRows = Box<dyn Fn(&App) -> Vec<RelatedRow>>;

/// Objects connected to the selected one, kept current as they change.
pub(super) struct RelatedPane {
  noun: &'static str,
  rows: FindRows,
  _state: Subscription,
}

impl RelatedPane {
  pub fn open(noun: &'static str, rows: impl Fn(&App) -> Vec<RelatedRow> + 'static, cx: &mut App) -> Pane {
    Pane::new(cx.new(|cx| Self {
      noun,
      rows: Box::new(rows),
      _state: cx.subscribe(&docker_state(cx), |_, _, _, cx| cx.notify()),
    }))
  }
}

impl Render for RelatedPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let rows = (self.rows)(cx);
    if rows.is_empty() {
      return message(
        Icon::new(AppIcon::Pod),
        format!("No {}", self.noun),
        format!("This object has no {} right now.", self.noun),
        cx,
      );
    }
    let theme = cx.theme();
    let (hover, muted, radius) = (theme.list_hover, theme.muted_foreground, theme.radius);
    div().size_full().child(pane_scroll(
      "related",
      v_flex().children(rows.into_iter().map(|row| {
        let object = row.object.clone();
        h_flex()
          .id(SharedString::from(format!("{}/{}", object.namespace, object.name)))
          .gap_2()
          .px_2()
          .py_1p5()
          .rounded(radius)
          .hover(|el| el.bg(hover))
          .child(status_dot(row.tone, cx))
          .child(div().flex_1().min_w_0().truncate().text_sm().child(object.name.clone()))
          .child(div().text_sm().text_color(muted).child(row.meta))
          .child(div().text_sm().child(row.status))
          .on_click(move |_, _, cx| services::open_object(&object, DetailTab::Info, cx))
      })),
    ))
  }
}

fn pod_row(pod: &PodInfo) -> RelatedRow {
  let restarts = match pod.restarts {
    0 => String::new(),
    1 => " · 1 restart".into(),
    n => format!(" · {n} restarts"),
  };
  RelatedRow {
    object: ObjectRef::of(pod),
    status: pod.status.clone().into(),
    tone: pod_tone(pod),
    meta: format!("{} ready{restarts} · {}", pod.ready, pod.age).into(),
  }
}

/// Pods in the workload's namespace that its selector matches.
pub(super) fn pods_of<T: ClusterObject>(
  workload: T,
  selector: fn(&T) -> &PodSelector,
) -> impl Fn(&App) -> Vec<RelatedRow> {
  move |cx| {
    docker_state(cx)
      .read(cx)
      .pods
      .iter()
      .filter(|pod| pod.namespace == workload.namespace() && selector(&workload).selects(&pod.labels))
      .map(pod_row)
      .collect()
  }
}

/// Pods the scheduler put on a node.
pub(super) fn pods_on(node: String) -> impl Fn(&App) -> Vec<RelatedRow> {
  move |cx| {
    docker_state(cx)
      .read(cx)
      .pods
      .iter()
      .filter(|pod| pod.node.as_ref() == Some(&node))
      .map(pod_row)
      .collect()
  }
}

pub(super) fn jobs_of(cron_job: &CronJobInfo) -> impl Fn(&App) -> Vec<RelatedRow> + use<> {
  let (name, namespace) = (cron_job.name.clone(), cron_job.namespace.clone());
  move |cx| {
    docker_state(cx)
      .read(cx)
      .jobs
      .iter()
      .filter(|job| job.namespace == namespace && job.cron_job.as_ref() == Some(&name))
      .map(|job| {
        let (status, tone) = ObjectScreen::status(job).unwrap_or_default();
        RelatedRow {
          object: ObjectRef::of(job),
          status,
          tone,
          meta: format!("{} · {}", job.duration, job.age).into(),
        }
      })
      .collect()
  }
}

pub(super) fn pods_mounting(claim: &PvcInfo, cx: &App) -> Vec<Item> {
  let pods = docker_state(cx).read(cx).pods.iter();
  let mounting = pods.filter(|pod| pod.namespace == claim.namespace && pod.pvc_claims.contains(&claim.name));
  mounting.map(pod_item).collect()
}

/// A pod that leads to its details.
fn pod_item(pod: &PodInfo) -> Item {
  let (label, tone) = ObjectScreen::status(pod).unwrap_or_default();
  let object = ObjectRef::of(pod);
  Item::new(AppIcon::Pod, pod.name.clone())
    .badge(label, tone)
    .opens(move |cx| services::open_object(&object, DetailTab::Info, cx))
}

/// Recent events the cluster recorded about one object.
pub(super) struct EventsPane {
  kind: &'static str,
  name: String,
  /// `None` for objects that aren't in one.
  namespace: Option<String>,
  _state: Subscription,
}

impl EventsPane {
  pub fn open(kind: &'static str, name: String, namespace: Option<String>, cx: &mut App) -> Pane {
    services::refresh_events(cx);
    Pane::new(cx.new(|cx| Self {
      kind,
      name,
      namespace,
      _state: cx.subscribe(&docker_state(cx), |_, _, _, cx| cx.notify()),
    }))
  }
}

impl Render for EventsPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let rows: Vec<_> = docker_state(cx)
      .read(cx)
      .events
      .iter()
      .filter(|event| {
        event.object_kind == self.kind
          && event.object_name == self.name
          && self
            .namespace
            .as_ref()
            .is_none_or(|namespace| event.namespace == *namespace)
      })
      .map(|event| {
        let tone = if event.event_type == "Warning" {
          Tone::Warning
        } else {
          Tone::Neutral
        };
        let times = if event.count > 1 {
          format!("{}× · ", event.count)
        } else {
          String::new()
        };
        v_flex()
          .gap_1()
          .child(
            h_flex()
              .gap_2()
              .child(status_dot(tone, cx))
              .child(
                div()
                  .flex_1()
                  .text_sm()
                  .font_weight(FontWeight::MEDIUM)
                  .child(event.reason.clone()),
              )
              .child(div().text_xs().text_color(muted).child(format!("{times}{}", event.age))),
          )
          .child(
            div()
              .pl_4()
              .text_sm()
              .text_color(muted)
              .whitespace_normal()
              .child(event.message.clone()),
          )
      })
      .collect();
    if rows.is_empty() {
      return message(
        Icon::new(AppIcon::Activity),
        "No recent events",
        "Kubernetes keeps events for about an hour.",
        cx,
      );
    }
    div()
      .size_full()
      .child(pane_scroll("events", v_flex().gap_4().children(rows)))
  }
}
