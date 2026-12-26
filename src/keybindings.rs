//! Every key the app reacts to.

use gpui_kit::{Action, App, KeyBinding, actions};

actions!(
  dockside,
  [
    // Navigation shortcuts
    GoToContainers,
    GoToCompose,
    GoToVolumes,
    GoToImages,
    GoToNetworks,
    GoToPods,
    GoToDeployments,
    GoToServices,
    GoToMachines,
    GoToActivityMonitor,
    GoToSettings,
    // Common actions
    Refresh,
    NewResource,
    OpenFinder,
    ShowKeyboardShortcuts,
    // Resource actions (work on selected resource)
    StartSelected,
    StopSelected,
    RestartSelected,
    DeleteSelected,
    ViewLogs,
    OpenTerminal,
    InspectSelected,
    // Search
    FocusSearch,
  ]
);

/// A key with the platform's main modifier: Command on macOS, else Control.
macro_rules! shortcut {
  ($key:literal) => {
    if cfg!(target_os = "macos") {
      concat!("cmd-", $key)
    } else {
      concat!("ctrl-", $key)
    }
  };
}

/// Bare keys would otherwise be taken from every text field and shell.
const NOT_TYPING: Option<&str> = Some("!Input && !Terminal");

/// On macOS shortcuts use Command, which shells never see. Elsewhere they use
/// Control, which belongs to the program running in the terminal.
const OUTSIDE_TERMINAL: Option<&str> = if cfg!(target_os = "macos") {
  None
} else {
  Some("!Terminal")
};

/// Where the bindings below apply.
pub const CONTEXT: &str = "DocksideApp";

/// A key, and what the shortcuts sheet says about it.
pub struct Shortcut {
  pub group: &'static str,
  pub what: &'static str,
  pub binding: KeyBinding,
}

const GO_TO: &str = "Go to";
const ANYWHERE: &str = "Anywhere";
const SELECTED: &str = "On what is selected";

fn on(
  group: &'static str,
  what: &'static str,
  key: &'static str,
  action: impl Action,
  context: Option<&'static str>,
) -> Shortcut {
  Shortcut {
    group,
    what,
    binding: KeyBinding::new(key, action, context),
  }
}

pub fn shortcuts() -> Vec<Shortcut> {
  vec![
    on(GO_TO, "Containers", shortcut!("1"), GoToContainers, OUTSIDE_TERMINAL),
    on(GO_TO, "Compose", shortcut!("2"), GoToCompose, OUTSIDE_TERMINAL),
    on(GO_TO, "Images", shortcut!("3"), GoToImages, OUTSIDE_TERMINAL),
    on(GO_TO, "Volumes", shortcut!("4"), GoToVolumes, OUTSIDE_TERMINAL),
    on(GO_TO, "Networks", shortcut!("5"), GoToNetworks, OUTSIDE_TERMINAL),
    on(GO_TO, "Pods", shortcut!("6"), GoToPods, OUTSIDE_TERMINAL),
    on(GO_TO, "Deployments", shortcut!("7"), GoToDeployments, OUTSIDE_TERMINAL),
    on(GO_TO, "Services", shortcut!("8"), GoToServices, OUTSIDE_TERMINAL),
    on(GO_TO, "Machines", shortcut!("9"), GoToMachines, OUTSIDE_TERMINAL),
    on(GO_TO, "Activity", shortcut!("0"), GoToActivityMonitor, OUTSIDE_TERMINAL),
    on(GO_TO, "Settings", shortcut!(","), GoToSettings, OUTSIDE_TERMINAL),
    on(ANYWHERE, "Find anything", shortcut!("k"), OpenFinder, OUTSIDE_TERMINAL),
    on(
      ANYWHERE,
      "Filter the list",
      shortcut!("f"),
      FocusSearch,
      OUTSIDE_TERMINAL,
    ),
    on(ANYWHERE, "Filter the list", "/", FocusSearch, NOT_TYPING),
    on(ANYWHERE, "Create", shortcut!("n"), NewResource, OUTSIDE_TERMINAL),
    on(ANYWHERE, "Refresh", shortcut!("r"), Refresh, OUTSIDE_TERMINAL),
    // The key that types a question mark.
    on(
      ANYWHERE,
      "Keyboard shortcuts",
      "shift-/",
      ShowKeyboardShortcuts,
      NOT_TYPING,
    ),
    on(SELECTED, "Start", shortcut!("enter"), StartSelected, OUTSIDE_TERMINAL),
    on(SELECTED, "Stop", shortcut!("."), StopSelected, OUTSIDE_TERMINAL),
    on(
      SELECTED,
      "Restart",
      shortcut!("shift-r"),
      RestartSelected,
      OUTSIDE_TERMINAL,
    ),
    on(
      SELECTED,
      "Delete",
      shortcut!("backspace"),
      DeleteSelected,
      OUTSIDE_TERMINAL,
    ),
    on(SELECTED, "Logs", shortcut!("l"), ViewLogs, OUTSIDE_TERMINAL),
    on(SELECTED, "Terminal", shortcut!("t"), OpenTerminal, OUTSIDE_TERMINAL),
    on(SELECTED, "Inspect", shortcut!("i"), InspectSelected, OUTSIDE_TERMINAL),
  ]
}

pub fn register_keybindings(cx: &mut App) {
  cx.bind_keys(shortcuts().into_iter().map(|shortcut| shortcut.binding));
}

#[cfg(test)]
mod tests {
  use gpui_kit::{KeyContext, Keystroke, TestAppContext};

  use super::*;

  #[gpui_kit::test]
  fn single_keys_are_left_to_text_fields_and_shells(cx: &mut TestAppContext) {
    cx.update(|cx| {
      register_keybindings(cx);
      let keymap = cx.key_bindings();
      let keymap = keymap.borrow();
      let bound = |key: &'static str, context: &'static str| {
        let contexts = [
          KeyContext::parse("DocksideApp").unwrap(),
          KeyContext::parse(context).unwrap(),
        ];
        let (bindings, _) = keymap.bindings_for_input(&[Keystroke::parse(key).unwrap()], &contexts);
        !bindings.is_empty()
      };
      for key in ["/", "shift-/"] {
        assert!(bound(key, "DataTable"), "{key} should work in lists");
        assert!(!bound(key, "Input"), "{key} must reach text fields");
        assert!(!bound(key, "Terminal"), "{key} must reach the shell");
      }
    });
  }
}
