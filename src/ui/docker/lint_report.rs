//! What hadolint found in a Dockerfile, next to the lines it is about.

use dockside_core::docker::{LintFinding, LintReport};
use gpui_kit::component::{
  ActiveTheme, Sizable,
  button::{Button, ButtonVariants},
  h_flex,
  scroll::ScrollableElement,
  v_flex,
};
use gpui_kit::{App, Context, Render, Window, div, prelude::*, rems};

use crate::ui::components::{Tone, status_dot};
use crate::ui::shell::DialogShell;

struct Findings {
  /// With the line each is about.
  findings: Vec<(LintFinding, String)>,
}

fn tone(level: &str) -> Tone {
  match level {
    "error" => Tone::Danger,
    "warning" => Tone::Warning,
    _ => Tone::Info,
  }
}

/// Where a rule is explained. Those of shell scripts come from `ShellCheck`.
fn explanation(code: &str) -> Option<String> {
  if code.starts_with("DL") {
    Some(format!("https://github.com/hadolint/hadolint/wiki/{code}"))
  } else if code.starts_with("SC") {
    Some(format!("https://www.shellcheck.net/wiki/{code}"))
  } else {
    None
  }
}

impl Findings {
  fn new(report: LintReport, dockerfile: &str) -> Self {
    let lines: Vec<&str> = dockerfile.lines().collect();
    let line_of = |finding: &LintFinding| {
      let ix = (finding.line as usize).checked_sub(1)?;
      lines.get(ix).map(|line| line.trim().to_string())
    };
    let mut findings: Vec<_> = report
      .findings
      .into_iter()
      .map(|finding| (line_of(&finding).unwrap_or_default(), finding))
      .map(|(line, finding)| (finding, line))
      .collect();
    findings.sort_by_key(|(finding, _)| finding.line);
    Self { findings }
  }
}

fn render_finding(ix: usize, finding: &LintFinding, line: &str, cx: &App) -> impl IntoElement + use<> {
  let theme = cx.theme();
  let explanation = explanation(&finding.code);
  let code = finding.code.clone();
  h_flex()
    .items_start()
    .gap_3()
    .py_3()
    .border_b_1()
    .border_color(theme.border)
    .child(div().pt_1p5().child(status_dot(tone(&finding.level), cx)))
    .child(
      v_flex()
        .flex_1()
        .min_w_0()
        .gap_1p5()
        .child(div().text_sm().child(finding.message.clone()))
        .when(!line.is_empty(), |el| {
          el.child(
            h_flex()
              .gap_3()
              .px_2()
              .py_1()
              .rounded(theme.radius)
              .bg(theme.muted)
              .font_family(theme.mono_font_family.clone())
              .text_xs()
              .child(
                div()
                  .flex_shrink_0()
                  .text_color(theme.muted_foreground)
                  .child(finding.line.to_string()),
              )
              .child(div().min_w_0().truncate().child(line.to_string())),
          )
        }),
    )
    .child(match explanation {
      Some(url) => Button::new(("rule", ix))
        .label(code)
        .link()
        .small()
        .tooltip("Read about this rule")
        .on_click(move |_, _, cx| cx.open_url(&url))
        .into_any_element(),
      None => div()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(code)
        .into_any_element(),
    })
}

impl Render for Findings {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let rows = self.findings.iter().enumerate();
    let rows = rows.map(|(ix, (finding, line))| render_finding(ix, finding, line, cx));
    div()
      .max_h(rems(32.))
      .overflow_y_scrollbar()
      .child(v_flex().pr_3().children(rows))
  }
}

pub fn open_lint_report(path: &std::path::Path, report: LintReport, window: &mut Window, cx: &mut App) {
  let dockerfile = std::fs::read_to_string(path).unwrap_or_default();
  let findings = cx.new(|_| Findings::new(report, &dockerfile));
  let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
  DialogShell::new(format!("Hints for {name}"))
    .width(720.)
    .show(findings, window, cx);
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn findings_come_with_their_lines_in_order() {
    let finding = |line| LintFinding {
      line,
      column: 1,
      code: String::new(),
      level: String::new(),
      message: String::new(),
    };
    let report = LintReport {
      findings: vec![finding(2), finding(9), finding(1)],
      ..Default::default()
    };
    let shown = Findings::new(report, "FROM alpine\n  RUN true\n").findings;
    let lines: Vec<_> = shown.iter().map(|(_, line)| line.as_str()).collect();
    assert_eq!(lines, ["FROM alpine", "RUN true", ""]);
  }

  #[test]
  fn rules_are_explained_where_they_come_from() {
    assert!(explanation("DL3008").unwrap().contains("hadolint"));
    assert!(explanation("SC2086").unwrap().contains("shellcheck"));
    assert_eq!(explanation("other"), None);
  }
}
