//! Directory listings from machines that only offer a shell (containers,
//! volumes and virtual machines), and safe changes to local files.

use std::cmp::Ordering;
use std::path::Path;

use anyhow::{Context as _, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
  pub name: String,
  pub path: String,
  pub is_dir: bool,
  pub is_symlink: bool,
  pub size: u64,
  pub permissions: String,
  pub owner: String,
  /// As the listing words it; `ls` implementations differ.
  pub modified: String,
}

impl FileEntry {
  pub fn display_size(&self) -> String {
    if self.is_dir {
      "-".to_string()
    } else {
      bytesize::ByteSize(self.size).to_string()
    }
  }
}

/// The entries `ls -la` printed for the directory `parent`, directories first.
pub fn parse_listing(output: &str, parent: &str) -> Vec<FileEntry> {
  let mut entries: Vec<FileEntry> = output.lines().filter_map(|line| parse_line(line, parent)).collect();
  entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
    (true, false) => Ordering::Less,
    (false, true) => Ordering::Greater,
    _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
  });
  entries
}

fn parse_line(line: &str, parent: &str) -> Option<FileEntry> {
  let mut rest = line;
  let mut field = || {
    let start = rest.trim_start();
    let end = start.find(char::is_whitespace)?;
    let (word, tail) = start.split_at(end);
    rest = tail;
    Some(word)
  };

  let permissions = field()?;
  if !permissions.starts_with(['-', 'd', 'l', 'b', 'c', 'p', 's']) || permissions.len() < 10 {
    return None;
  }
  let _links = field()?;
  let owner = field()?;
  let _group = field()?;
  let size = if permissions.starts_with(['b', 'c']) {
    // Devices have a major and minor number in place of a size.
    let _major = field()?;
    let _minor = field()?;
    0
  } else {
    field()?.parse().ok()?
  };
  // `2026-01-31 10:00`, or `Jan 31 10:00`.
  let date = field()?;
  let modified = if date.contains('-') {
    format!("{date} {}", field()?)
  } else {
    format!("{date} {} {}", field()?, field()?)
  };

  // Exactly one space separates the date from the name, which may itself
  // start with, end with, or contain runs of spaces.
  let shown = rest.strip_prefix(' ')?;
  let is_symlink = permissions.starts_with('l');
  let name = match shown.split_once(" -> ") {
    Some((name, _)) if is_symlink => name,
    _ => shown,
  };
  if matches!(name, "" | "." | "..") {
    return None;
  }
  Some(FileEntry {
    name: name.to_string(),
    path: format!("{}/{name}", parent.trim_end_matches('/')),
    is_dir: permissions.starts_with('d'),
    is_symlink,
    size,
    permissions: permissions.to_string(),
    owner: owner.to_string(),
    modified,
  })
}

/// Quote text so that `sh` takes it as one word.
pub fn shell_quote(text: &str) -> String {
  format!("'{}'", text.replace('\'', r"'\''"))
}

/// Replace a file's contents in one step, so that a failure cannot leave half
/// of them. A link stays a link, and permissions stay as they are; a new file
/// is readable by its owner only.
pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> Result<()> {
  let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
  let name = resolved.file_name().unwrap_or_default().to_string_lossy();
  let partial = resolved.with_file_name(format!(".{name}.dockside.tmp"));
  write_private(&partial, bytes).with_context(|| format!("writing {}", partial.display()))?;
  if let Ok(existing) = std::fs::metadata(&resolved) {
    std::fs::set_permissions(&partial, existing.permissions())
      .with_context(|| format!("setting permissions on {}", partial.display()))?;
  }
  std::fs::rename(&partial, &resolved).with_context(|| format!("replacing {}", resolved.display()))
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
  use std::io::Write;
  let mut options = std::fs::OpenOptions::new();
  options.write(true).create(true).truncate(true);
  #[cfg(unix)]
  std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
  options.open(path)?.write_all(bytes)
}

#[cfg(test)]
mod tests {
  use super::*;

  const BUSYBOX: &str = "\
total 316
drwxr-xr-x    3 root     root          4096 Dec 25 22:32 .
drwxr-xr-x    1 root     root          4096 Dec 25 22:32 ..
-rw-r--r--    1 root     root        307200 Dec 25 22:32 blob.bin
drwxr-xr-x    3 root     root          4096 Dec 25 22:32 conf dir
lrwxrwxrwx    1 root     root             8 Dec 25 22:32 dlink -> conf dir
-rw-r--r--    1 app      app             10 Dec 25  2024 app  two.toml
crw-rw-rw-    1 root     root        1,   3 Dec 25 22:32 null";

  #[test]
  fn reads_the_listing_of_a_small_image() {
    let entries = parse_listing(BUSYBOX, "/etc/");
    let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["conf dir", "app  two.toml", "blob.bin", "dlink", "null"]);
    assert_eq!(entries[0].path, "/etc/conf dir");
    assert_eq!(entries[1].owner, "app");
    assert_eq!(entries[1].modified, "Dec 25 2024");
    assert_eq!(entries[2].size, 307_200);
    assert!(entries[3].is_symlink);
  }

  #[test]
  fn reads_iso_dates() {
    let line = "-rw-r--r-- 1 root root 12 2026-01-31 10:00 a -> b";
    let entries = parse_listing(line, "/");
    assert_eq!(entries[0].name, "a -> b", "only links have a target");
    assert_eq!(entries[0].path, "/a -> b");
    assert_eq!(entries[0].modified, "2026-01-31 10:00");
  }

  #[test]
  fn error_text_is_not_an_entry() {
    assert_eq!(parse_listing("ls: /x: No such file or directory", "/"), []);
  }

  #[test]
  fn sizes_are_only_shown_for_files() {
    let mut entry = parse_listing(BUSYBOX, "/").remove(0);
    assert_eq!(entry.display_size(), "-");
    entry.is_dir = false;
    entry.size = 0;
    assert_eq!(entry.display_size(), "0 B");
    entry.size = 500;
    assert_eq!(entry.display_size(), "500 B");
    entry.size = 1536;
    assert_eq!(entry.display_size(), "1.5 KiB");
    entry.size = 5 * 1024 * 1024;
    assert_eq!(entry.display_size(), "5.0 MiB");
    entry.size = 2 * 1024 * 1024 * 1024;
    assert_eq!(entry.display_size(), "2.0 GiB");
    entry.is_symlink = true;
    entry.size = 42;
    assert_eq!(entry.display_size(), "42 B");
  }

  #[test]
  fn quoted_text_is_one_word() {
    assert_eq!(shell_quote("it's; rm -rf $HOME"), r"'it'\''s; rm -rf $HOME'");
  }
}
