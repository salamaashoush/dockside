//! Global keyboard shortcuts and keybinding management
//!
//! This module provides keyboard shortcuts for:
//! - Navigation between views (Cmd+1-9)
//! - Common actions (refresh, new, etc.)
//! - Command palette (Cmd+K)
//! - Help overlay (?)

use gpui_kit::{App, KeyBinding, actions};

// ==================== Global Navigation Actions ====================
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
    OpenCommandPalette,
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

/// Register all keybindings for the application
pub fn register_keybindings(cx: &mut App) {
  // Navigation shortcuts (Cmd+1 through Cmd+0)
  cx.bind_keys([
    // Primary views (Cmd+1-5)
    KeyBinding::new(shortcut!("1"), GoToContainers, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("2"), GoToCompose, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("3"), GoToImages, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("4"), GoToVolumes, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("5"), GoToNetworks, OUTSIDE_TERMINAL),
    // Kubernetes views (Cmd+6-8)
    KeyBinding::new(shortcut!("6"), GoToPods, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("7"), GoToDeployments, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("8"), GoToServices, OUTSIDE_TERMINAL),
    // Other views (Cmd+9, Cmd+0)
    KeyBinding::new(shortcut!("9"), GoToMachines, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("0"), GoToActivityMonitor, OUTSIDE_TERMINAL),
    // Settings (Cmd+,)
    KeyBinding::new(shortcut!(","), GoToSettings, OUTSIDE_TERMINAL),
    // Common actions
    KeyBinding::new(shortcut!("r"), Refresh, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("n"), NewResource, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("k"), OpenCommandPalette, OUTSIDE_TERMINAL),
    KeyBinding::new("shift-/", ShowKeyboardShortcuts, NOT_TYPING), // ? key
    // Resource actions (work on selected resource)
    KeyBinding::new(shortcut!("enter"), StartSelected, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("."), StopSelected, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("shift-r"), RestartSelected, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("backspace"), DeleteSelected, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("l"), ViewLogs, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("t"), OpenTerminal, OUTSIDE_TERMINAL),
    KeyBinding::new(shortcut!("i"), InspectSelected, OUTSIDE_TERMINAL),
    // Search
    KeyBinding::new(shortcut!("f"), FocusSearch, OUTSIDE_TERMINAL),
    KeyBinding::new("/", FocusSearch, NOT_TYPING),
  ]);
}

/// Keyboard shortcuts data for display in the help overlay
pub struct KeyboardShortcut {
  pub keys: &'static str,
  pub description: &'static str,
  pub category: &'static str,
}

/// Get all keyboard shortcuts for display
pub fn get_all_shortcuts() -> Vec<KeyboardShortcut> {
  vec![
    // Navigation
    KeyboardShortcut {
      keys: "Cmd+1",
      description: "Go to Containers",
      category: "Navigation",
    },
    KeyboardShortcut {
      keys: "Cmd+2",
      description: "Go to Compose",
      category: "Navigation",
    },
    KeyboardShortcut {
      keys: "Cmd+3",
      description: "Go to Images",
      category: "Navigation",
    },
    KeyboardShortcut {
      keys: "Cmd+4",
      description: "Go to Volumes",
      category: "Navigation",
    },
    KeyboardShortcut {
      keys: "Cmd+5",
      description: "Go to Networks",
      category: "Navigation",
    },
    KeyboardShortcut {
      keys: "Cmd+6",
      description: "Go to Pods",
      category: "Navigation",
    },
    KeyboardShortcut {
      keys: "Cmd+7",
      description: "Go to Deployments",
      category: "Navigation",
    },
    KeyboardShortcut {
      keys: "Cmd+8",
      description: "Go to Services",
      category: "Navigation",
    },
    KeyboardShortcut {
      keys: "Cmd+9",
      description: "Go to Machines",
      category: "Navigation",
    },
    KeyboardShortcut {
      keys: "Cmd+0",
      description: "Go to Activity Monitor",
      category: "Navigation",
    },
    KeyboardShortcut {
      keys: "Cmd+,",
      description: "Go to Settings",
      category: "Navigation",
    },
    // General
    KeyboardShortcut {
      keys: "Cmd+K",
      description: "Open Command Palette",
      category: "General",
    },
    KeyboardShortcut {
      keys: "Cmd+R",
      description: "Refresh current view",
      category: "General",
    },
    KeyboardShortcut {
      keys: "Cmd+N",
      description: "Create new resource",
      category: "General",
    },
    KeyboardShortcut {
      keys: "Cmd+F or /",
      description: "Focus search",
      category: "General",
    },
    KeyboardShortcut {
      keys: "?",
      description: "Show keyboard shortcuts",
      category: "General",
    },
    // Resource Actions
    KeyboardShortcut {
      keys: "Cmd+Enter",
      description: "Start selected (container/machine)",
      category: "Actions",
    },
    KeyboardShortcut {
      keys: "Cmd+.",
      description: "Stop selected (container/machine)",
      category: "Actions",
    },
    KeyboardShortcut {
      keys: "Cmd+Shift+R",
      description: "Restart selected resource",
      category: "Actions",
    },
    KeyboardShortcut {
      keys: "Cmd+Backspace",
      description: "Delete selected resource",
      category: "Actions",
    },
    KeyboardShortcut {
      keys: "Cmd+L",
      description: "View logs (container/pod)",
      category: "Actions",
    },
    KeyboardShortcut {
      keys: "Cmd+T",
      description: "Open terminal (container/pod)",
      category: "Actions",
    },
    KeyboardShortcut {
      keys: "Cmd+I",
      description: "Inspect (container/image)",
      category: "Actions",
    },
  ]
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
