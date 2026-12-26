//! Which files are shown, and in what order.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use dockside_core::files::FileEntry;

use crate::ui::resource::natural_cmp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
  Name,
  Size,
  Modified,
  Permissions,
}

pub struct Row {
  pub entry: Rc<FileEntry>,
  /// Folders between it and the one that is shown.
  pub depth: usize,
  pub is_open: bool,
}

/// What is known of the folders, and which are unfolded.
pub struct Tree {
  folders: HashMap<String, Vec<Rc<FileEntry>>>,
  open: HashSet<String>,
  pub order: (Column, bool),
  pub shows_hidden: bool,
  /// In lower case.
  pub filter: String,
}

impl Tree {
  pub fn new() -> Self {
    Self {
      folders: HashMap::new(),
      open: HashSet::new(),
      order: (Column::Name, true),
      shows_hidden: true,
      filter: String::new(),
    }
  }

  pub fn set_folder(&mut self, path: &str, entries: Vec<FileEntry>) {
    self
      .folders
      .insert(path.to_string(), entries.into_iter().map(Rc::new).collect());
  }

  pub fn knows(&self, path: &str) -> bool {
    self.folders.contains_key(path)
  }

  /// Forget a folder, which may be gone.
  pub fn forget(&mut self, path: &str) {
    self.folders.remove(path);
    self.open.remove(path);
  }

  pub fn is_open(&self, path: &str) -> bool {
    self.open.contains(path)
  }

  pub fn set_open(&mut self, path: &str, is_open: bool) {
    if is_open {
      self.open.insert(path.to_string());
    } else {
      self.open.remove(path);
    }
  }

  /// The folders below `root` that are unfolded.
  pub fn unfolded(&self, root: &str) -> Vec<String> {
    let below = format!("{}/", root.trim_end_matches('/'));
    self
      .open
      .iter()
      .filter(|path| path.starts_with(&below))
      .cloned()
      .collect()
  }

  pub fn has(&self, folder: &str, name: &str) -> bool {
    let entries = self.folders.get(folder).into_iter().flatten();
    entries.into_iter().any(|entry| entry.name == name)
  }

  /// Turn the order around, or sort by another column.
  pub fn sort_by(&mut self, column: Column) {
    let is_same = self.order.0 == column;
    // The largest and the latest are what people look for.
    let first = !matches!(column, Column::Size | Column::Modified);
    self.order = (column, if is_same { !self.order.1 } else { first });
  }

  pub fn rows(&self, root: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    self.add_rows(root, 0, &mut rows);
    rows
  }

  fn add_rows(&self, folder: &str, depth: usize, rows: &mut Vec<Row>) {
    let entries = self.folders.get(folder).into_iter().flatten();
    let mut entries: Vec<&Rc<FileEntry>> = entries
      .filter(|entry| self.shows_hidden || !entry.name.starts_with('.'))
      .collect();
    entries.sort_by(|a, b| self.compare(a, b));
    for entry in entries {
      let is_open = entry.is_dir && self.is_open(&entry.path);
      let place = rows.len();
      rows.push(Row {
        entry: Rc::clone(entry),
        depth,
        is_open,
      });
      if is_open {
        self.add_rows(&entry.path, depth + 1, rows);
      }
      let is_match = self.filter.is_empty() || entry.name.to_lowercase().contains(&self.filter);
      // A folder stays for what was found in it.
      if !is_match && rows.len() == place + 1 {
        rows.pop();
      }
    }
  }

  fn compare(&self, a: &FileEntry, b: &FileEntry) -> std::cmp::Ordering {
    let (column, is_ascending) = self.order;
    let by_name = || natural_cmp(&a.name, &b.name);
    let order = match column {
      Column::Name => by_name(),
      Column::Size => a.size.cmp(&b.size),
      Column::Modified => a.modified.cmp(&b.modified),
      Column::Permissions => a.permissions.cmp(&b.permissions),
    };
    let order = if is_ascending { order } else { order.reverse() };
    // Folders stay on top whatever the order.
    b.is_dir.cmp(&a.is_dir).then(order).then_with(by_name)
  }
}

/// Every folder on the way to `path`, from the root, with its name.
pub fn ancestors(path: &str) -> Vec<(String, String)> {
  let mut found = vec![("/".to_string(), "/".to_string())];
  let mut so_far = String::new();
  for segment in path.split('/').filter(|segment| !segment.is_empty()) {
    so_far = format!("{so_far}/{segment}");
    found.push((segment.to_string(), so_far.clone()));
  }
  found
}

#[cfg(test)]
mod tests {
  use super::*;

  fn entry(folder: &str, name: &str, is_dir: bool, size: u64) -> FileEntry {
    FileEntry {
      name: name.into(),
      path: dockside_core::files::join(folder, name),
      is_dir,
      is_symlink: false,
      is_broken: false,
      size,
      permissions: String::new(),
      owner: String::new(),
      modified: None,
      modified_text: String::new(),
    }
  }

  fn tree() -> Tree {
    let mut tree = Tree::new();
    let root = vec![
      entry("/", "b10", false, 1),
      entry("/", "b9", false, 3),
      entry("/", ".hidden", false, 2),
      entry("/", "etc", true, 0),
    ];
    tree.set_folder("/", root);
    tree.set_folder(
      "/etc",
      vec![entry("/etc", "hosts", false, 5), entry("/etc", "nginx", true, 0)],
    );
    tree
  }

  fn shown(tree: &Tree) -> Vec<(String, usize)> {
    let rows = tree.rows("/").into_iter();
    rows.map(|row| (row.entry.name.clone(), row.depth)).collect()
  }

  fn names(tree: &Tree) -> Vec<String> {
    shown(tree).into_iter().map(|(name, _)| name).collect()
  }

  #[test]
  fn folders_unfold_where_they_are() {
    let mut tree = tree();
    assert_eq!(names(&tree), ["etc", ".hidden", "b9", "b10"]);
    tree.set_open("/etc", true);
    let expected = [
      ("etc", 0),
      ("nginx", 1),
      ("hosts", 1),
      (".hidden", 0),
      ("b9", 0),
      ("b10", 0),
    ];
    assert_eq!(shown(&tree), expected.map(|(name, depth)| (name.to_string(), depth)));
    assert_eq!(tree.unfolded("/"), ["/etc"]);
    assert_eq!(tree.unfolded("/etc"), Vec::<String>::new());
  }

  #[test]
  fn a_filter_keeps_the_way_to_what_it_finds() {
    let mut tree = tree();
    tree.set_open("/etc", true);
    tree.filter = "host".into();
    assert_eq!(names(&tree), ["etc", "hosts"]);
    tree.set_open("/etc", false);
    assert_eq!(names(&tree), Vec::<String>::new());
  }

  #[test]
  fn sizes_begin_with_the_largest() {
    let mut tree = tree();
    tree.shows_hidden = false;
    tree.sort_by(Column::Size);
    assert_eq!(names(&tree), ["etc", "b9", "b10"]);
    tree.sort_by(Column::Size);
    assert_eq!(names(&tree), ["etc", "b10", "b9"]);
  }

  #[test]
  fn paths_lead_back_to_the_root() {
    let steps: Vec<_> = ancestors("/etc/nginx").into_iter().map(|(_, path)| path).collect();
    assert_eq!(steps, ["/", "/etc", "/etc/nginx"]);
    assert_eq!(ancestors("/").len(), 1);
  }
}
