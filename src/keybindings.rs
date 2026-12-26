//! Every key the app reacts to.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, Unbind, actions};

use crate::state::settings_state;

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

/// Something the app does at the press of a key.
pub struct Shortcut {
  pub group: &'static str,
  /// Unique, except for a second key that does the same.
  pub what: &'static str,
  pub default_key: &'static str,
  action: Box<dyn Action>,
}

const GO_TO: &str = "Go to";
const ANYWHERE: &str = "Anywhere";
const SELECTED: &str = "On what is selected";
pub const GROUPS: [&str; 3] = [GO_TO, ANYWHERE, SELECTED];

fn on(group: &'static str, what: &'static str, default_key: &'static str, action: impl Action) -> Shortcut {
  Shortcut {
    group,
    what,
    default_key,
    action: Box::new(action),
  }
}

pub fn shortcuts() -> Vec<Shortcut> {
  vec![
    on(GO_TO, "Containers", shortcut!("1"), GoToContainers),
    on(GO_TO, "Compose", shortcut!("2"), GoToCompose),
    on(GO_TO, "Images", shortcut!("3"), GoToImages),
    on(GO_TO, "Volumes", shortcut!("4"), GoToVolumes),
    on(GO_TO, "Networks", shortcut!("5"), GoToNetworks),
    on(GO_TO, "Pods", shortcut!("6"), GoToPods),
    on(GO_TO, "Deployments", shortcut!("7"), GoToDeployments),
    on(GO_TO, "Services", shortcut!("8"), GoToServices),
    on(GO_TO, "Machines", shortcut!("9"), GoToMachines),
    on(GO_TO, "Activity", shortcut!("0"), GoToActivityMonitor),
    on(GO_TO, "Settings", shortcut!(","), GoToSettings),
    on(ANYWHERE, "Find anything", shortcut!("k"), OpenFinder),
    on(ANYWHERE, "Filter the list", shortcut!("f"), FocusSearch),
    on(ANYWHERE, "Filter the list", "/", FocusSearch),
    on(ANYWHERE, "Create", shortcut!("n"), NewResource),
    on(ANYWHERE, "Refresh", shortcut!("r"), Refresh),
    on(ANYWHERE, "Keyboard shortcuts", "shift-/", ShowKeyboardShortcuts),
    on(SELECTED, "Start", shortcut!("enter"), StartSelected),
    on(SELECTED, "Stop", shortcut!("."), StopSelected),
    on(SELECTED, "Restart", shortcut!("shift-r"), RestartSelected),
    on(SELECTED, "Delete", shortcut!("backspace"), DeleteSelected),
    on(SELECTED, "Logs", shortcut!("l"), ViewLogs),
    on(SELECTED, "Terminal", shortcut!("t"), OpenTerminal),
    on(SELECTED, "Inspect", shortcut!("i"), InspectSelected),
  ]
}

type Chosen = BTreeMap<String, String>;

impl Shortcut {
  /// The key the user chose, or the default. A second key can't be chosen.
  pub fn key<'a>(&self, chosen: &'a Chosen) -> &'a str
  where
    'static: 'a,
  {
    let is_second = self.default_key == "/";
    let chosen = chosen.get(self.what).filter(|_| !is_second);
    chosen.map_or(self.default_key, String::as_str)
  }
}

/// How `key` is written on a keyboard.
pub fn keystroke(key: &str, cx: &App) -> Option<Keystroke> {
  Keystroke::parse_with_os(key, cx.platform_info().os).ok()
}

/// Whether pressing this can't be meant as typing.
fn is_command(key: &Keystroke) -> bool {
  let held = key.modifiers;
  let is_function_key = key.key.len() > 1 && key.key.starts_with('f') && key.key[1..].parse::<u8>().is_ok();
  held.platform || held.control || held.alt || is_function_key
}

fn binding(key: &str, action: Box<dyn Action>, cx: &App) -> Option<KeyBinding> {
  let context = if is_command(&keystroke(key, cx)?) {
    OUTSIDE_TERMINAL
  } else {
    NOT_TYPING
  };
  let context = context.and_then(|context| KeyBindingContextPredicate::parse(context).ok());
  KeyBinding::load(key, action, context.map(Rc::new), false, None, cx).ok()
}

fn bind(chosen: &Chosen, cx: &mut App) {
  let bindings: Vec<KeyBinding> = shortcuts()
    .into_iter()
    .filter_map(|shortcut| {
      let key = shortcut.key(chosen).to_string();
      binding(&key, shortcut.action.boxed_clone(), cx).or_else(|| {
        tracing::warn!("{key} isn't a key, so {} keeps its own", shortcut.what);
        binding(shortcut.default_key, shortcut.action, cx)
      })
    })
    .collect();
  cx.bind_keys(bindings);
}

pub fn register_keybindings(cx: &mut App) {
  let chosen = settings_state(cx).read(cx).settings.shortcuts.clone();
  bind(&chosen, cx);
}

/// Use the keys in the settings instead of those chosen `before`.
pub fn rebind(before: &Chosen, cx: &mut App) {
  let released: Vec<KeyBinding> = shortcuts()
    .iter()
    .filter_map(|shortcut| {
      let action = Unbind(shortcut.action.name().into());
      binding(shortcut.key(before), Box::new(action), cx)
    })
    .collect();
  cx.bind_keys(released);
  register_keybindings(cx);
}

/// The choice to save when `key` is pressed for `what`, or why it can't be
/// that one.
pub fn choose(what: &str, key: &Keystroke, chosen: &Chosen, cx: &App) -> Result<String, String> {
  if !is_command(key) {
    let modifier = if cfg!(target_os = "macos") {
      "Command"
    } else {
      "Control"
    };
    return Err(format!("Hold {modifier} or Alt as well"));
  }
  let other = shortcuts().into_iter().find(|shortcut| {
    let taken = keystroke(shortcut.key(chosen), cx);
    let is_same = |taken: Keystroke| taken.modifiers == key.modifiers && taken.key == key.key;
    shortcut.what != what && taken.is_some_and(is_same)
  });
  match other {
    Some(other) => Err(format!("Already used for “{}”", other.what)),
    None => Ok(key.unparse(cx.platform_info().os)),
  }
}

#[cfg(test)]
mod tests {
  use gpui_kit::{KeyContext, Keystroke, TestAppContext};

  use super::*;

  #[gpui_kit::test]
  fn single_keys_are_left_to_text_fields_and_shells(cx: &mut TestAppContext) {
    cx.update(|cx| {
      bind(&Chosen::new(), cx);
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

  #[gpui_kit::test]
  fn a_key_belongs_to_one_shortcut(cx: &mut TestAppContext) {
    cx.update(|cx| {
      let pressed = |key: &str| keystroke(key, cx).unwrap();
      let mut chosen = Chosen::new();
      let taken = shortcuts()
        .into_iter()
        .find(|shortcut| shortcut.what == "Logs")
        .unwrap();
      let taken = pressed(taken.default_key);
      assert_eq!(
        choose("Terminal", &taken, &chosen, cx),
        Err("Already used for “Logs”".into())
      );
      assert!(choose("Terminal", &pressed("j"), &chosen, cx).is_err());
      let free = choose("Terminal", &pressed("ctrl-shift-j"), &chosen, cx).unwrap();
      assert_eq!(keystroke(&free, cx), Some(pressed("ctrl-shift-j")));
      chosen.insert("Logs".into(), free);
      assert!(choose("Terminal", &taken, &chosen, cx).is_ok());
    });
  }

  #[gpui_kit::test]
  fn every_default_key_is_used_once(cx: &mut TestAppContext) {
    cx.update(|cx| {
      let mut keys: Vec<&str> = shortcuts().iter().map(|shortcut| shortcut.default_key).collect();
      assert!(keys.iter().all(|key| keystroke(key, cx).is_some()));
      let count = keys.len();
      keys.sort_unstable();
      keys.dedup();
      assert_eq!(keys.len(), count);
    });
  }
}
